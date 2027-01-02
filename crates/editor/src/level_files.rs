//! A level in several files (issue #337, ADR 0105), as the editor holds it:
//! one document, whose scene has every file's roots ([`Entity::part`] says
//! whose each is). A save writes the files that changed and no other.
//!
//! Two things are kept apart. **What is on the screen** of a part besides its
//! entities ([`Shown`]) goes with the scene: an undo brings both back, of a
//! part that could not be read too. **What the disk has** ([`OnDisk`],
//! [`Now`]) is no edit, and no undo changes it. The document is clean when the
//! first says what the second does, file by file, and a save goes over a text
//! only when it was on the screen, or somebody was told that the save
//! replaces it. One that is no scene is never written over.

use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use trino_scene::level::{self, Level, Part, part_file, part_name_problem, read_part, real_file};
use trino_scene::{Entity, Prefab, Scene};

use crate::changes::same_head;
use crate::doc::{Doc, DocKind, Saving, same_sort, text_of};

/// A part of the level as it is on the screen, besides its entities.
#[derive(Clone, Debug)]
pub struct Shown {
    /// What its file says besides its entities.
    own: Scene,
    /// Why its entities are not in the scene, when they are not. Nothing
    /// writes such a part.
    out: Option<Out>,
}

#[derive(Clone, Debug)]
enum Out {
    /// For the list: its name is none, or another one there has its file.
    List(String),
    /// For its file, as it was then; what is wrong with it now is in
    /// [`Files::now`].
    File,
}

/// The parts on the screen, in the order of the scene's list.
pub type Parts = Arc<Vec<Shown>>;

/// Do the two say the same?
pub fn same_parts(a: &Parts, b: &Parts) -> bool {
    let same =
        |(a, b): (&Shown, &Shown)| a.out.is_some() == b.out.is_some() && same_head(&a.own, &b.own);
    Arc::ptr_eq(a, b) || a.len() == b.len() && a.iter().zip(b.iter()).all(same)
}

/// Has each file of the level the same roots in both, in the same order?
pub fn same_roots(a: &Scene, b: &Scene) -> bool {
    if a.parts.is_empty() || a.entities.len() != b.entities.len() {
        return false;
    }
    let by_file = |s: &Scene| {
        let mut order: Vec<usize> = (0..s.entities.len()).collect();
        order.sort_by_key(|i| s.entities[*i].part);
        order
    };
    let (a_order, b_order) = (by_file(a), by_file(b));
    let mut both = a_order.into_iter().zip(b_order);
    both.all(|(i, j)| {
        trino_scene::tally::visit();
        a.entities[i] == b.entities[j]
    })
}

/// Put the roots of `held` in the order `now` has them in between its files,
/// each file's keeping theirs. `false`, and nothing moved, when a file has
/// another number of them.
pub fn in_the_order_of(held: &mut Scene, now: &Scene) -> bool {
    let counts = |s: &Scene| {
        let mut of: BTreeMap<u16, usize> = BTreeMap::new();
        for e in &s.entities {
            trino_scene::tally::visit();
            *of.entry(e.part).or_default() += 1;
        }
        of
    };
    if counts(held) != counts(now) {
        return false;
    }
    let mut of: BTreeMap<u16, VecDeque<Entity>> = BTreeMap::new();
    for e in std::mem::take(&mut held.entities) {
        of.entry(e.part).or_default().push_back(e);
    }
    let next = |e: &Entity| of.get_mut(&e.part)?.pop_front();
    held.entities = now.entities.iter().filter_map(next).collect();
    true
}

/// Where a part is, and the text it had when it was last read here, or
/// written: a save changes in it only what differs. Empty when it never was.
#[derive(Clone, Debug)]
struct OnDisk {
    file: PathBuf,
    /// The file itself, when `file` is a link to it.
    real: PathBuf,
    text: Arc<str>,
}

/// What a file has that is not that text.
#[derive(Clone, Debug, PartialEq)]
enum What {
    /// No file, and how that is said.
    Gone(String),
    /// No scene, or none a part can be, and why. (No text: it is not even
    /// that.)
    Broken(Option<Arc<str>>, String),
    Other(Arc<str>),
}

/// What somebody was told of it.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
enum Told {
    No,
    /// It came while there were edits here, and a save that was asked for
    /// keeps those. Undone, there is nothing to keep ([`Doc::let_go`]).
    Edits,
    /// The next save that is asked for goes over it.
    Over,
    /// A save of this document left it so: any save goes over it.
    Ours,
}

#[derive(Clone, Debug)]
struct Now {
    what: What,
    told: Told,
}

/// The document's own file among the names of the parts.
const OWN: &str = "";

/// The files of a level in several. (Shared with the copies an autosave
/// takes.)
#[derive(Clone, Debug, Default)]
pub struct Files {
    shown: Parts,
    /// By name, those taken off the list too: an undo brings them back.
    disk: Arc<BTreeMap<String, OnDisk>>,
    /// The files that have something else, as far as it is known; the
    /// document's own is [`OWN`].
    now: Arc<BTreeMap<String, Now>>,
    /// Where the text of the document's own file was read or written, when
    /// the document has moved since (Save As).
    own_at: Option<PathBuf>,
}

/// A file as it was just read.
enum Got {
    Scene(Arc<str>, Box<Scene>),
    Not(What),
}

impl Got {
    fn what(&self) -> What {
        match self {
            Got::Scene(text, _) => What::Other(text.clone()),
            Got::Not(what) => what.clone(),
        }
    }

    /// The part called `name` that has this, and its entities.
    fn part(&self, name: &str) -> (Shown, Vec<Entity>) {
        match self {
            Got::Scene(_, scene) => {
                let mut own = Scene::clone(scene);
                let entities = std::mem::take(&mut own.entities);
                (Shown { own, out: None }, entities)
            }
            Got::Not(_) => (Shown::out(name, Out::File), Vec::new()),
        }
    }
}

/// What the file of `part`, just read, has when it is no part.
fn no_part(part: &Part) -> Option<What> {
    let why = part.broken.clone()?;
    let text = || (!part.text.is_empty()).then(|| part.text.as_str().into());
    Some(match part.file.exists() {
        true => What::Broken(text(), why),
        false => What::Gone(why),
    })
}

impl Shown {
    fn new(own: Scene) -> Shown {
        Shown { own, out: None }
    }

    fn out(name: &str, why: Out) -> Shown {
        Shown {
            own: blank(name),
            out: Some(why),
        }
    }

    /// Is it out for its place in the list, whatever its file has?
    fn refused(&self) -> bool {
        matches!(self.out, Some(Out::List(_)))
    }
}

/// What a part called `name` says with nothing in it.
fn blank(name: &str) -> Scene {
    Scene::new(name.rsplit('/').next().unwrap_or(name))
}

/// `file` as the watcher names it when it is a link to another.
pub fn real(file: &Path) -> PathBuf {
    let real = real_file(file);
    match real.strip_prefix(real_file(Path::new(""))) {
        Ok(inside) => inside.to_path_buf(),
        Err(_) => real,
    }
}

/// The file a write of `file` goes to, a link to one that is not there
/// followed too.
fn written_to(file: &Path) -> PathBuf {
    let mut at = file.to_path_buf();
    // (A circle of links ends the write, not this.)
    for _ in 0..40 {
        let Ok(to) = std::fs::read_link(&at) else {
            break;
        };
        at = at.parent().map_or_else(|| to.clone(), |p| p.join(&to));
    }
    real_file(&at)
}

#[cfg(test)]
thread_local! {
    /// The next write of this thread ends after so many bytes, as on a full
    /// disk.
    pub(crate) static CUT: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// Write `text` as the whole of `file`.
fn write(file: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(test)]
    if let Some(at) = CUT.take() {
        std::fs::write(file, &text.as_bytes()[..at.min(text.len())])?;
        return Err(std::io::ErrorKind::StorageFull.into());
    }
    std::fs::write(file, text)
}

/// Which of `names`, the list of the level at `path`, are no part whatever
/// their files have.
fn refused(path: &Path, names: &[String]) -> Vec<bool> {
    let own = (!names.is_empty()).then(|| real_file(path));
    let mut seen = std::collections::BTreeSet::new();
    let refused = |(i, name): (usize, &String)| {
        let file = real_file(&part_file(path, name));
        let bad = part_name_problem(name).is_some() || Some(&file) == own.as_ref();
        bad || i >= usize::from(u16::MAX) || !seen.insert(file)
    };
    names.iter().enumerate().map(refused).collect()
}

/// Part `i` of `names`, which is [`refused`].
fn refusal(path: &Path, names: &[String], i: usize) -> Shown {
    // (`level` has the words.)
    let why = read_part(path, names, i).0.broken;
    let why = why.unwrap_or_else(|| "its file changed its name just now".into());
    Shown::out(&names[i], Out::List(why))
}

impl Files {
    pub fn shown(&self) -> &Parts {
        &self.shown
    }

    pub fn show(&mut self, parts: Parts) {
        self.shown = parts;
    }

    /// Did a save leave the file of `part` (none: the document's own) half
    /// written?
    pub(crate) fn left_half(&self, part: Option<&str>) -> bool {
        let now = self.now.get(part.unwrap_or(OWN));
        now.is_some_and(|n| n.told == Told::Ours)
    }

    /// Is there no file of `part` any more (none: the document's own)?
    pub(crate) fn is_gone(&self, part: Option<&str>) -> bool {
        let now = self.now.get(part.unwrap_or(OWN));
        now.is_some_and(|n| matches!(n.what, What::Gone(_)))
    }

    /// Is what a save would write of `file` what was last read of it? (Its
    /// text, or with another program's beside it, what that says: a save of an
    /// older version writes the number of this one.)
    pub(crate) fn as_read(&self, kind: &DocKind, file: &Changed) -> bool {
        if file.text == file.was {
            return true;
        }
        let read = |text: &str| match file.part {
            Some(_) => Scene::from_ron(text).ok(),
            None => crate::app::parse_doc(kind, text).ok(),
        };
        let other = self.now.contains_key(file.part.unwrap_or(OWN));
        other && read(file.was).is_some_and(|was| read(&file.text) == Some(was))
    }

    /// The file `name` of the level at `path` has `text`, and it is read here,
    /// or was written.
    fn text_is(&mut self, path: &Path, name: &str, text: Arc<str>) {
        self.forget(name);
        if name == OWN {
            self.own_at = None;
        } else {
            let file = part_file(path, name);
            let real = real(&file);
            let disk = OnDisk { file, real, text };
            Arc::make_mut(&mut self.disk).insert(name.into(), disk);
        }
    }

    /// The file has `what`, and it is not what is here.
    fn has(&mut self, path: &Path, name: &str, what: What, told: Told) {
        if name != OWN && !self.disk.contains_key(name) {
            self.text_is(path, name, "".into());
        }
        let told = match self.now.get(name) {
            Some(now) if now.what == what && now.told > told => now.told,
            _ => told,
        };
        Arc::make_mut(&mut self.now).insert(name.into(), Now { what, told });
    }

    /// It has nothing else, as far as it is known.
    fn forget(&mut self, name: &str) {
        if self.now.contains_key(name) {
            Arc::make_mut(&mut self.now).remove(name);
        }
    }

    /// The parts of `level`, whose own file is at `path`, as they were just
    /// read. Gives its scene.
    fn take(&mut self, path: &Path, level: Level) -> Scene {
        let names = &level.scene.parts;
        let refused = refused(path, names);
        let parts = names.iter().zip(level.parts).zip(refused);
        let parts = parts.map(|((name, part), refused)| match no_part(&part) {
            Some(_) if refused => Shown::out(name, Out::List(part.broken.unwrap_or_default())),
            Some(what) => {
                self.has(path, name, what, Told::No);
                Shown::out(name, Out::File)
            }
            None => {
                self.text_is(path, name, part.text.into());
                Shown::new(part.own)
            }
        });
        let parts: Vec<Shown> = parts.collect();
        self.shown = Arc::new(parts);
        level.scene
    }
}

/// A file whose text a save writes.
pub struct Changed<'a> {
    pub file: PathBuf,
    /// The part it is; none for the document's own file.
    pub part: Option<&'a str>,
    /// The text it had when it was last read.
    pub was: &'a str,
    pub text: String,
}

/// A file a save wrote.
#[derive(Debug, PartialEq)]
pub struct Written {
    pub file: PathBuf,
    pub text: Arc<str>,
    /// The comments of the old text the new one lacks.
    pub lost: Vec<String>,
}

#[cfg(test)]
thread_local! {
    /// How many times a thread worked out the text of every file.
    pub static WORKED_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a save of the document at `path` writes: its own file, and of a level
/// in several files those that do not have what is here, its own last (it
/// never lists a part that has no file yet).
pub fn changed<'a>(
    kind: &DocKind,
    path: &Path,
    scene: &'a Scene,
    disk_text: &'a str,
    files: &'a Files,
) -> Vec<Changed<'a>> {
    #[cfg(test)]
    WORKED_OUT.set(WORKED_OUT.get() + 1);
    let own = |text| Changed {
        file: path.to_path_buf(),
        part: None,
        was: disk_text,
        text,
    };
    // A file that is broken on disk and has no edit here: there is nothing to
    // write in it, and it holds back no other.
    // (The file a Save As goes to was never read: it is not one of those.)
    let elsewhere = files.own_at.as_deref().is_some_and(|at| at != path);
    let broken = |name: &str| {
        let now = files.now.get(name);
        now.is_some_and(|n| matches!(n.what, What::Broken(..)) && n.told != Told::Ours)
            && !(name == OWN && elsewhere)
    };
    if scene.parts.is_empty() {
        let unedited = || crate::app::parse_doc(kind, disk_text).is_ok_and(|was| was == *scene);
        return match broken(OWN) && unedited() {
            true => Vec::new(),
            false => vec![own(text_of(kind, scene, disk_text))],
        };
    }
    // (A file somebody deleted, or a level saved under another name. With
    // what it had here it gets the text it had.)
    let other = |name: &str, file: &Path| {
        !broken(name) && (files.now.contains_key(name) || !file.is_file())
    };
    let parts = scene.parts.iter().zip(files.shown.iter()).enumerate();
    let parts = parts.filter(|(_, (_, part))| part.out.is_none());
    let parts = parts.filter_map(|(i, (name, part))| {
        let disk = files.disk.get(name)?;
        let now = level::part_scene(scene, &part.own, i);
        let text = match Scene::from_ron(&disk.text).is_ok_and(|was| was == now) {
            true => other(name, &disk.file).then(|| disk.text.to_string())?,
            false => now.to_ron_over(&disk.text),
        };
        Some(Changed {
            file: disk.file.clone(),
            part: Some(name),
            was: &disk.text,
            text,
        })
    });
    let mut out: Vec<Changed> = parts.collect();
    let same = || other(OWN, path).then(|| disk_text.to_string());
    out.extend(level::own_text(scene, disk_text).or_else(same).map(own));
    out
}

/// What became of a change of a file outside.
#[derive(Clone, Debug, PartialEq)]
pub enum Outside {
    /// It has what was known.
    Same,
    /// It was read: an undoable step.
    Read,
    /// It was not, for the edits here; how that is said.
    Left(String),
    /// Its text is no scene, or no part, and why.
    Broken(String),
    /// There is no such file any more.
    Gone,
}

/// The number [`Entity::part`] gives to part `i` (from 0).
fn mark(i: usize) -> u16 {
    i as u16 + 1
}

fn marked(mut entities: Vec<Entity>, i: usize) -> Vec<Entity> {
    entities.iter_mut().for_each(|e| e.part = mark(i));
    entities
}

/// The roots of file `whose` of the level, as they are in it.
fn roots(scene: &Scene, whose: u16) -> Vec<Entity> {
    let roots = scene.entities.iter().filter(|e| e.part == whose);
    roots.cloned().collect()
}

/// `scene` with `entities` as what part `i` has.
fn with_part(scene: &Scene, i: usize, entities: Vec<Entity>) -> Scene {
    let mut scene = scene.clone();
    scene.entities.retain(|e| e.part != mark(i));
    scene.entities.extend(marked(entities, i));
    scene.entities.sort_by_key(|e| e.part);
    scene
}

/// `parts` with `part` as the `i`-th.
fn with_shown(parts: &Parts, i: usize, part: Shown) -> Parts {
    let mut parts = parts.clone();
    if let Some(slot) = Arc::make_mut(&mut parts).get_mut(i) {
        *slot = part;
    }
    parts
}

/// What a level's own file has, the parts still listed.
fn own_scene(scene: &Scene) -> Scene {
    let mut own = scene.clone();
    own.entities.retain(|e| e.part == 0);
    own.entities.iter_mut().for_each(level::clear);
    own
}

/// Where the part called `name` is in a level, of those that are one.
fn place(scene: &Scene, parts: &Parts, name: &str) -> Option<usize> {
    let mut parts = scene.parts.iter().zip(parts.iter());
    parts.position(|(n, part)| n == name && !part.refused())
}

impl Doc {
    /// The scene whose own file is `path`, with `text`, and its parts from
    /// disk.
    pub fn open(path: PathBuf, text: String) -> Result<Doc, String> {
        let mut files = Files::default();
        let scene = files.take(&path, Level::open(&path, &text)?);
        Ok(Doc::with(path, scene, text, files))
    }

    fn shown(&self, i: usize) -> Option<&Shown> {
        self.files.shown.get(i)
    }

    /// What part `i` (from 0) says besides its entities.
    #[cfg(test)]
    pub(crate) fn own_of(&self, i: usize) -> Option<&Scene> {
        self.shown(i).map(|part| &part.own)
    }

    /// Where part `i` (from 0) is.
    pub fn part_file(&self, i: usize) -> Option<PathBuf> {
        let name = self.scene.parts.get(i)?;
        Some(part_file(&self.path, name))
    }

    /// Why part `i` (from 0) is not in the level, when it is not.
    pub fn part_out(&self, i: usize) -> Option<String> {
        let name = self.scene.parts.get(i)?;
        match self.shown(i)?.out.as_ref()? {
            Out::List(why) => Some(why.clone()),
            Out::File => Some(match self.files.now.get(name).map(|n| &n.what) {
                Some(What::Gone(why) | What::Broken(_, why)) => why.clone(),
                Some(What::Other(_)) | None => format!(
                    "part `{name}`: its file is mended, and an undo took what it has off the \
                     level: redo, or File › Revert, brings it back"
                ),
            }),
        }
    }

    /// The part called `name` on the screen.
    fn placed(&self, name: &str) -> Option<usize> {
        place(&self.scene, &self.files.shown, name)
    }

    /// Which of its files `file` is, by name.
    fn name_of(&self, file: &Path) -> Option<&str> {
        if self.path == file {
            return Some(OWN);
        }
        self.part_at(file).map(|i| &*self.scene.parts[i])
    }

    /// Which part of the level `file` is, from 0.
    fn part_at(&self, file: &Path) -> Option<usize> {
        let mut parts = self.scene.parts.iter().zip(self.files.shown.iter());
        parts.position(|(name, part)| {
            let disk = self.files.disk.get(name).filter(|_| !part.refused());
            disk.is_some_and(|d| d.file == file || d.real == file)
        })
    }

    /// Is `file` this document's, its own or a part's?
    pub fn holds(&self, file: &Path) -> bool {
        self.path == file || self.part_at(file).is_some()
    }

    /// Its own file and those of its parts, and what those that are links lead
    /// to.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        let parts = self.scene.parts.iter();
        let parts = parts.filter_map(|n| self.files.disk.get(n));
        let parts = parts.flat_map(|d| {
            let real = (d.real != d.file).then_some(&*d.real);
            std::iter::once(&*d.file).chain(real)
        });
        std::iter::once(&*self.path).chain(parts)
    }

    /// Why each part that is not in the level is not.
    pub fn broken_parts(&self) -> Vec<String> {
        let parts = 0..self.scene.parts.len();
        parts.filter_map(|i| self.part_out(i)).collect()
    }

    fn changed(&self) -> Vec<Changed<'_>> {
        changed(
            &self.kind,
            &self.path,
            &self.scene,
            &self.disk_text,
            &self.files,
        )
    }

    /// The files a save has something for. (The text of each is worked out:
    /// not for every frame, [`Doc::unsaved_of`].)
    pub fn unsaved(&self) -> Vec<PathBuf> {
        match self.dirty() {
            true => self.changed().into_iter().map(|c| c.file).collect(),
            false => Vec::new(),
        }
    }

    /// What is not saved and no save can: the parts that are not on the screen
    /// while their files have something, and the files that are broken on disk
    /// and have no edit here.
    pub fn never_saved(&self) -> Vec<String> {
        let parts = self.scene.parts.iter().zip(self.files.shown.iter());
        let parts = parts.enumerate().filter(|(_, (name, part))| {
            let now = self.files.now.get(*name).map(|n| &n.what);
            matches!(part.out, Some(Out::File)) && matches!(now, None | Some(What::Other(_)))
        });
        let mut out: Vec<String> = parts.filter_map(|(i, _)| self.part_out(i)).collect();
        let broken = self.files.now.iter().filter(|(name, now)| {
            let here = name.is_empty()
                || self
                    .placed(name)
                    .is_some_and(|i| self.files.shown[i].out.is_none());
            here && matches!(now.what, What::Broken(..))
                && now.told != Told::Ours
                && !self.edited(name)
        });
        out.extend(broken.map(|(name, now)| {
            let file = self.file(name).display();
            match self.other_sort(name, &now.what) {
                Some(e) => format!("{e}: {file} is left as it is"),
                None => {
                    format!("{file} is broken on disk and is not written: mend it or delete it")
                }
            }
        }));
        out
    }

    /// Why a prefab's own file, which does not read as this document, is no
    /// broken one: it is a prefab of the other sort now.
    fn other_sort(&self, name: &str, what: &What) -> Option<String> {
        let (DocKind::Prefab { logical, variant }, What::Broken(Some(text), _)) =
            (&self.kind, what)
        else {
            return None;
        };
        let there = Prefab::from_ron(text).ok().filter(|_| name == OWN)?;
        same_sort(logical, *variant, &there).err()
    }

    /// Is its own file gone, or a text that is no scene?
    pub(crate) fn own_is_lost(&self) -> bool {
        let now = self.files.now.get(OWN).map(|n| &n.what);
        matches!(now, Some(What::Gone(_) | What::Broken(..)))
    }

    /// Is there something of the document's own to write: an edit, or a file
    /// that is gone? (Another program's text alone is not.)
    pub(crate) fn has_own_work(&self) -> bool {
        let gone = |now: &Now| matches!(now.what, What::Gone(_));
        self.dirty()
            && (!self.unwritten.is_empty()
                || self.files.now.values().any(gone)
                || self.level_files().iter().any(|name| self.edited(name)))
    }

    /// Its own file is at `path` from now on.
    pub fn is_at(&mut self, path: PathBuf) {
        self.files.own_at.get_or_insert_with(|| self.path.clone());
        self.path = path;
        self.files.forget(OWN);
        let had = self.text(OWN).is_some();
        let got = self.look(OWN);
        // (A scene that was never saved has no file to miss.)
        if let Some(got) = got.filter(|g| had || !matches!(g, Got::Not(What::Gone(_)))) {
            self.has(OWN, &got, Told::No);
        }
        self.files_moved();
    }

    /// Has `name` something here that its file had not when it was last read?
    fn edited(&self, name: &str) -> bool {
        if name == OWN {
            let one_file = self.scene.parts.is_empty() && self.saved().0.parts.is_empty();
            if one_file && !self.files.now.contains_key(OWN) {
                return self.differs_from_saved();
            }
            return match crate::app::parse_doc(&self.kind, &self.disk_text) {
                Ok(was) => own_scene(&self.scene) != was,
                Err(_) => self.differs_from_saved(),
            };
        }
        let part = self.placed(name).map(|i| &self.files.shown[i]);
        let was = || self.text(name).and_then(|t| Scene::from_ron(t).ok());
        part.is_some_and(|p| p.out.is_none()) && !was().is_some_and(|was| self.says(name, &was))
    }

    /// Where root `at` of `file` is here.
    pub fn root_of(&self, file: &Path, at: usize) -> Option<usize> {
        let whose = match self.part_at(file) {
            _ if self.path == file => 0,
            Some(i) => i + 1,
            None => return None,
        };
        let places = level::places(&self.scene);
        places.iter().position(|p| *p == (whose, at))
    }

    /// The file of the entity at `path`, and where it is there: what
    /// [`Doc::root_of`] undoes.
    pub fn in_file(&self, path: &[usize]) -> (&Path, Vec<usize>) {
        let mut at = path.to_vec();
        let part = self.whose(path).checked_sub(1);
        let name = part.and_then(|i| self.scene.parts.get(i));
        let file = name
            .and_then(|n| self.files.disk.get(n))
            .map_or(&*self.path, |d| &*d.file);
        if let Some(root) = at.first_mut().filter(|_| !self.scene.parts.is_empty()) {
            let (before, rest) = self
                .scene
                .entities
                .split_at((*root).min(self.scene.entities.len()));
            let own = rest.first().map_or(0, |e| e.part);
            *root = before.iter().filter(|e| e.part == own).count();
        }
        (file, at)
    }

    /// The level as one scene: what the bake makes of its files.
    pub fn flat(&self) -> Result<Scene, String> {
        if let Some(why) = self.broken_parts().into_iter().next() {
            return Err(why);
        }
        let parts = self.files.shown.iter().map(|part| Part {
            file: PathBuf::new(),
            text: String::new(),
            own: part.own.clone(),
            broken: None,
        });
        let (scene, parts) = (self.scene.clone(), parts.collect());
        Ok(Level { scene, parts }.flat())
    }

    /// What the file of `name` has.
    fn read(&self, name: &str) -> Got {
        if name != OWN {
            let (part, mut entities) = read_part(&self.path, &[name.to_string()], 0);
            if let Some(what) = no_part(&part) {
                return Got::Not(what);
            }
            entities.iter_mut().for_each(level::clear);
            let mut scene = part.own;
            scene.entities = entities;
            return Got::Scene(part.text.into(), Box::new(scene));
        }
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) => {
                let why = format!("cannot read {}: {e}", self.path.display());
                return Got::Not(match e.kind() {
                    std::io::ErrorKind::NotFound => What::Gone(why),
                    _ => What::Broken(None, why),
                });
            }
        };
        match crate::app::parse_doc(&self.kind, &text) {
            Ok(scene) => Got::Scene(text.into(), Box::new(scene)),
            Err(why) => Got::Not(What::Broken(Some(text.into()), why)),
        }
    }

    /// The text of `name` when it was last read here, or written; none when it
    /// never was.
    fn text(&self, name: &str) -> Option<&Arc<str>> {
        let text = match name {
            OWN => Some(&self.disk_text),
            name => self.files.disk.get(name).map(|d| &d.text),
        };
        text.filter(|t| !t.is_empty())
    }

    /// What the file of `name` has, when that is not the text it had.
    fn look(&self, name: &str) -> Option<Got> {
        let file = match name {
            OWN => self.path.clone(),
            name => part_file(&self.path, name),
        };
        let same = |text: &Arc<str>| {
            let now = std::fs::read_to_string(&file);
            now.is_ok_and(|now| *now == **text)
        };
        let known = self.text(name);
        (!known.is_some_and(same)).then(|| self.read(name))
    }

    /// The text `name` has is here: it is read, or was written.
    fn text_is(&mut self, name: &str, text: Arc<str>) {
        let path = self.path.clone();
        self.files.text_is(&path, name, text.clone());
        if name == OWN {
            self.disk_text = text;
        }
        self.files_moved();
    }

    /// Its own file has `text`, and what that says is here.
    pub(crate) fn own_read(&mut self, text: Arc<str>) {
        self.text_is(OWN, text);
    }

    /// The file of `name` has what was `got`, whatever is here.
    fn has(&mut self, name: &str, got: &Got, told: Told) {
        let path = self.path.clone();
        let what = got.what();
        let known = self.files.now.get(name).is_some_and(|n| n.what == what);
        self.files.has(&path, name, what, told);
        self.files_moved();
        if !known {
            self.saved_has(name, got);
        }
    }

    /// The file of `name` has the text it had again.
    fn is_back(&mut self, name: &str) {
        if !self.files.now.contains_key(name) {
            return;
        }
        self.files.forget(name);
        self.files_moved();
        if let Some(got) = self.known(name) {
            self.saved_has(name, &got);
        }
    }

    /// What the text says that `name` had.
    fn known(&self, name: &str) -> Option<Got> {
        let text = self.text(name)?.clone();
        let scene = match name {
            OWN => crate::app::parse_doc(&self.kind, &text).ok()?,
            _ => Scene::from_ron(&text).ok()?,
        };
        Some(Got::Scene(text, Box::new(scene)))
    }

    /// What the files have is what they had, and what was `got` for `name`.
    fn saved_has(&mut self, name: &str, got: &Got) {
        let (scene, parts) = self.saved();
        if name == OWN {
            // (No scene to compare with otherwise: `own_is_lost`.)
            if let Got::Scene(_, own) = got {
                let mut read = BTreeMap::new();
                let own = Scene::clone(own);
                let (scene, parts) = self.joined(scene, parts, own, &mut read);
                self.compare_with(&scene, &parts);
            }
            return;
        }
        if let Some(i) = place(scene, parts, name) {
            let (part, entities) = got.part(name);
            let (scene, parts) = (with_part(scene, i, entities), with_shown(parts, i, part));
            self.compare_with(&scene, &parts);
        }
    }

    /// The level whose own file says `own`: with the parts as they are in
    /// `from`, and from disk, by `read`, those that are not there.
    fn joined(
        &self,
        from: &Scene,
        shown: &Parts,
        own: Scene,
        read: &mut BTreeMap<String, Got>,
    ) -> (Scene, Parts) {
        let mut scene = own;
        let names = scene.parts.clone();
        let refused = refused(&self.path, &names);
        let mut parts = Vec::with_capacity(names.len());
        for (i, name) in names.iter().enumerate() {
            if refused[i] {
                parts.push(refusal(&self.path, &names, i));
                continue;
            }
            let (part, entities) = match place(from, shown, name) {
                Some(old) => (shown[old].clone(), roots(from, mark(old))),
                None => {
                    let got = read.entry(name.clone());
                    got.or_insert_with(|| self.read(name)).part(name)
                }
            };
            parts.push(part);
            scene.entities.extend(marked(entities, i));
        }
        (scene, Arc::new(parts))
    }

    /// What was `got` of a part that comes to be on the screen.
    fn came(&mut self, name: &str, got: &Got) {
        match got {
            Got::Scene(text, _) => {
                self.text_is(name, text.clone());
                self.saved_has(name, got);
            }
            Got::Not(_) => self.has(name, got, Told::No),
        }
    }

    /// The document shows what its own file says now, `own`: an undoable step.
    fn reload_own(&mut self, text: Arc<str>, own: Scene) {
        let mut read = BTreeMap::new();
        let clean = !self.differs_from_saved();
        let here = self.joined(&self.scene, &self.files.shown, own.clone(), &mut read);
        let saved = (!clean).then(|| {
            let (scene, parts) = self.saved();
            self.joined(scene, parts, own, &mut read)
        });
        self.step_to(here.0, here.1);
        self.text_is(OWN, text);
        match saved {
            Some((scene, parts)) => self.compare_with(&scene, &parts),
            None => self.saved_as_it_is(),
        }
        for (name, got) in &read {
            if self.placed(name).is_some() {
                self.came(name, got);
            }
        }
    }

    /// The level shows what the file of its part `name` has now: an undoable
    /// step.
    fn reload_part(&mut self, name: &str, got: &Got) {
        let Some(i) = self.placed(name) else { return };
        let (part, entities) = got.part(name);
        let scene = with_part(&self.scene, i, entities);
        let parts = with_shown(&self.files.shown, i, part);
        self.step_to(scene, parts);
        self.came(name, got);
    }

    /// Why what `file`, one of this document's, has now is not read: there are
    /// edits here that would go.
    fn kept_from(&self, name: &str, now: &Scene) -> Option<String> {
        let file = self.file(name).display().to_string();
        let keeps = "Save keeps yours, File › Revert loads the file's";
        if self.edited(name) {
            return Some(format!(
                "{file} changed on disk, but you have unsaved edits: {keeps}"
            ));
        }
        let gone = |n: &&String| name == OWN && !now.parts.contains(n) && self.edited(n);
        let gone: Vec<String> = self.scene.parts.iter().filter(gone).cloned().collect();
        (!gone.is_empty()).then(|| {
            let names = gone.join("`, `");
            format!(
                "{file} changed on disk and does not list `{names}` any more, but you have \
                 unsaved edits there: {keeps}"
            )
        })
    }

    /// Is what is here of `name` what `now` says?
    fn says(&self, name: &str, now: &Scene) -> bool {
        if name == OWN {
            return own_scene(&self.scene) == *now;
        }
        self.placed(name).is_some_and(|i| {
            let part = &self.files.shown[i];
            part.out.is_none() && level::part_scene(&self.scene, &part.own, i) == *now
        })
    }

    fn file(&self, name: &str) -> &Path {
        let disk = self.files.disk.get(name);
        disk.map_or(&*self.path, |d| &*d.file)
    }

    /// `file`, one of this document's, changed on disk. It is read, an undoable
    /// step, and the edits of the other files stay, unsaved; with edits of its
    /// own it is left. A text that is no scene changes nothing here.
    pub fn outside(&mut self, file: &Path) -> Outside {
        let Some(name) = self.name_of(file).map(str::to_string) else {
            return Outside::Same;
        };
        let out = self
            .placed(&name)
            .is_some_and(|i| self.files.shown[i].out.is_some());
        let got = match self.look(&name) {
            Some(got) => got,
            // (Broken, shown so, and mended to the text it had.)
            None => match self.known(&name).filter(|_| out) {
                Some(got) => got,
                None => {
                    self.is_back(&name);
                    return Outside::Same;
                }
            },
        };
        let now = self.files.now.get(&name);
        let now = now.filter(|n| n.what == got.what());
        let (known, told) = (now.is_some(), now.is_some_and(|n| n.told > Told::No));
        match &got {
            Got::Not(_) if known => Outside::Same,
            Got::Not(what) => {
                let what = what.clone();
                self.has(&name, &got, Told::No);
                match what {
                    What::Broken(_, why) => Outside::Broken(why),
                    _ => Outside::Gone,
                }
            }
            Got::Scene(text, now) => {
                // (The same edit in both, or another layout.)
                if !out && self.says(&name, now) {
                    self.text_is(&name, text.clone());
                    self.saved_has(&name, &got);
                    return Outside::Read;
                }
                if let Some(why) = self.kept_from(&name, now) {
                    self.has(&name, &got, Told::Edits);
                    // (Known is not told: a save goes over it from here on.)
                    return match told {
                        true => Outside::Same,
                        false => Outside::Left(why),
                    };
                }
                match &*name {
                    OWN => self.reload_own(text.clone(), Scene::clone(now)),
                    name => self.reload_part(name, &got),
                }
                Outside::Read
            }
        }
    }

    /// All its files as they are on disk, `text` being its own.
    pub fn revert(&mut self, text: String) -> Result<(), String> {
        if self.is_prefab() {
            let scene = crate::app::parse_doc(&self.kind, &text)?;
            self.commit(true);
            self.reload_from(scene, text);
            return Ok(());
        }
        let level = Level::open(&self.path, &text)?;
        let mut files = self.files.clone();
        let scene = files.take(&self.path, level);
        let parts = files.shown.clone();
        (self.files.disk, self.files.now) = (files.disk, files.now);
        self.step_to(scene, parts);
        self.text_is(OWN, text.into());
        self.saved_as_it_is();
        Ok(())
    }

    /// Edits of the document's own file (`part`: none) or of one of its parts,
    /// kept from a session that died: an undoable step, and unsaved. (Whoever
    /// asked for them was told that they replace what the file has.)
    pub fn recover_file(&mut self, part: Option<&str>, kept: Scene) -> Result<(), String> {
        let Some(name) = part else {
            let mut read = BTreeMap::new();
            let (scene, parts) = self.joined(&self.scene, &self.files.shown, kept, &mut read);
            self.step_to(scene, parts);
            for (name, got) in &read {
                self.came(name, got);
            }
            self.goes_over_own();
            return Ok(());
        };
        let i = self.placed(name).ok_or_else(|| {
            let level = self.path.display();
            format!("{level} does not list the part `{name}` any more")
        })?;
        let mut own = kept;
        let entities = std::mem::take(&mut own.entities);
        let scene = with_part(&self.scene, i, entities);
        let parts = with_shown(&self.files.shown, i, Shown::new(own));
        self.step_to(scene, parts);
        self.goes_over(name, Told::Over);
        Ok(())
    }

    pub(crate) fn goes_over_own(&mut self) {
        self.goes_over(OWN, Told::Over);
    }

    /// What the file of `name` has now is written over, as `told` says.
    fn goes_over(&mut self, name: &str, told: Told) {
        if let Some(got) = self.look(name) {
            self.has(name, &got, told);
        }
    }

    /// The scene `text` has, as the file of `name`.
    fn parse(&self, name: &str, text: &str) -> Option<Scene> {
        match name {
            OWN => crate::app::parse_doc(&self.kind, text).ok(),
            _ => Scene::from_ron(text).ok(),
        }
    }

    /// What another program wrote over edits here is kept from them only while
    /// they are here. With them gone, what is shown is not what the file has:
    /// that is said, once, and a save asks again. (Not loaded by itself: the
    /// edits are a redo away, and loading would end that.)
    pub(crate) fn let_go(&mut self) {
        let told = self.files.now.iter().filter(|(name, now)| {
            now.told == Told::Edits
                && (name.is_empty() || self.scene.parts.iter().any(|p| p == *name))
        });
        let gone: Vec<String> = told
            .filter(|(name, now)| {
                let What::Other(text) = &now.what else {
                    return false;
                };
                let now = self.parse(name, text);
                now.is_some_and(|now| self.kept_from(name, &now).is_none())
            })
            .map(|(name, _)| name.clone())
            .collect();
        for name in gone {
            if let Some(now) = Arc::make_mut(&mut self.files.now).get_mut(&name) {
                now.told = Told::No;
            }
            let file = self.file(&name).display();
            self.news.push(format!(
                "{file} has another program's changes, not shown here: File › Revert loads \
                 what the file has"
            ));
        }
    }

    /// Was the text `file` has kept out for edits that are gone? Written again,
    /// it is loaded.
    pub fn takes_now(&self, file: &Path) -> bool {
        let Some(name) = self.name_of(file) else {
            return false;
        };
        let Some(What::Other(text)) = self.files.now.get(name).map(|n| &n.what) else {
            return false;
        };
        let now = self.parse(name, text);
        now.is_some_and(|now| self.kept_from(name, &now).is_none())
    }

    /// May a save go over what each of its files has, the parts too? Not over
    /// a text that was never shown here, unless somebody was told that a save
    /// replaces it and this is one that was asked for; never over a broken one.
    /// The error tells them. (What runs the files asks before it does: it would
    /// run what is not on the screen.)
    pub fn may_write(&mut self, by: Saving) -> Result<(), String> {
        self.let_go();
        let mut no = Vec::new();
        for name in self.level_files() {
            match self.placed(&name).and_then(|i| self.part_out(i)) {
                Some(why) => no.push(why),
                None => no.extend(self.may_write_file(&name, None, by).err()),
            }
        }
        match no.is_empty() {
            true => Ok(()),
            false => Err(no.join("; ")),
        }
    }

    /// The names of its files: its own, and each part its list has that is
    /// one, on the screen or not.
    fn level_files(&self) -> Vec<String> {
        let mut names = vec![OWN.to_string()];
        for name in &self.scene.parts {
            if self.placed(name).is_some() && !names.contains(name) {
                names.push(name.clone());
            }
        }
        names
    }

    /// May a save write `text` in the file of `name`? With no text: has the
    /// file what may be run, or written over?
    fn may_write_file(&mut self, name: &str, text: Option<&str>, by: Saving) -> Result<(), String> {
        let Some(got) = self.look(name) else {
            return Ok(());
        };
        let now = self.files.now.get(name).filter(|n| n.what == got.what());
        let told = now.map_or(Told::No, |n| n.told);
        let asked = by == Saving::Asked;
        let path = self.file(name).to_path_buf();
        let file = path.display().to_string();
        let (why, told) = match &got {
            Got::Not(What::Gone(_)) => return Ok(()),
            _ if told == Told::Ours || told == Told::Over && asked => return Ok(()),
            Got::Scene(now, _) if text.is_some_and(|text| **now == *text) => return Ok(()),
            Got::Scene(_, now) if text.is_none() && self.says(name, now) => return Ok(()),
            Got::Scene(_, now) => {
                let edits = self.kept_from(name, now).is_some();
                // (The edits it was kept from are still here.)
                if told == Told::Edits && edits && asked {
                    return Ok(());
                }
                let how = match by {
                    Saving::Asked => "Save again to replace them",
                    Saving::OnTheWay => "File › Save replaces them",
                };
                let why = match self.says(name, now) {
                    // (Its content is here: only its text is another.)
                    true => {
                        let how = match by {
                            Saving::Asked => "Save again to write over it",
                            Saving::OnTheWay => "File › Save writes over it",
                        };
                        format!(
                            "{file} was written again by another program in another layout; \
                             what it says is what is shown here. {how}; File › Revert takes the \
                             file as it is"
                        )
                    }
                    false => format!(
                        "{file} has another program's changes, which are not in what is shown \
                         here. {how}; File › Revert loads what the file has"
                    ),
                };
                (why, if edits { Told::Edits } else { Told::Over })
            }
            Got::Not(_) if path.is_dir() => {
                let why = format!(
                    "cannot write {file}: there is a folder in its place; mend it or delete \
                     it, then save"
                );
                (why, Told::No)
            }
            Got::Not(what) => {
                let why = match what {
                    What::Broken(_, why) => why,
                    _ => "",
                };
                let why = match self.other_sort(name, what) {
                    Some(e) => format!(
                        "{e}: no save goes over it. Undo the edits here to leave {file} as it is"
                    ),
                    None => format!(
                        "{file} is broken on disk, and no save goes over it: what it has can \
                         not be read until it is corrected: mend it or delete it, then save \
                         ({why})"
                    ),
                };
                (why, Told::No)
            }
        };
        self.has(name, &got, told);
        Err(why)
    }

    /// Write to disk the files that changed ([`changed`]): all of them, or none
    /// and why, when one may not be written. The only way there is.
    pub fn save(&mut self, by: Saving) -> Result<Vec<Written>, String> {
        self.sync();
        self.let_go();
        // (A file that broke with no word of it is heard of now, to stay out;
        // one that was broken, or gone, as it is now.)
        for name in self.level_files() {
            match self.look(&name) {
                None => self.is_back(&name),
                Some(got) => {
                    let broke = matches!(got, Got::Not(What::Broken(..)));
                    if broke || self.files.now.contains_key(&name) {
                        self.has(&name, &got, Told::No);
                    }
                }
            }
        }
        let (files, disk) = (self.files.clone(), self.disk_text.clone());
        let texts = changed(&self.kind, &self.path, &self.scene, &disk, &files);
        let texts: Vec<_> = texts
            .into_iter()
            .map(|c| {
                let lost = trino_scene::lost_comments(c.was, &c.text);
                (c.part.unwrap_or(OWN).to_string(), c.file, c.text, lost)
            })
            .collect();
        // (Two names may turn out to be one file: the second would be written
        // over the first.)
        let mut to: BTreeMap<PathBuf, &Path> = BTreeMap::new();
        for (_, file, ..) in &texts {
            if let Some(other) = to.insert(written_to(file), file) {
                return Err(format!(
                    "nothing was saved: {} and {} are one file",
                    other.display(),
                    file.display()
                ));
            }
        }
        // (An entity may have gone from one of them to another.)
        let may = texts
            .iter()
            .map(|(name, _, text, _)| self.may_write_file(name, Some(text), by));
        let refused: Vec<String> = may.filter_map(Result::err).collect();
        if !refused.is_empty() {
            return Err(format!("nothing was saved: {}", refused.join("; ")));
        }
        let all: Vec<String> = texts.iter().map(|(n, ..)| self.label(n)).collect();
        let mut written = Vec::with_capacity(texts.len());
        let mut done: Vec<String> = Vec::new();
        for (name, file, text, lost) in texts {
            let before = std::fs::read(&file).ok();
            let folder = file.parent().map_or(Ok(()), std::fs::create_dir_all);
            let folder =
                folder.map_err(|e| format!("cannot make the folder of {}: {e}", file.display()));
            let wrote = folder.and_then(|()| {
                write(&file, &text).map_err(|e| format!("cannot write {}: {e}", file.display()))
            });
            if let Err(e) = wrote {
                // (It may have half of the text: that is nobody's. One that is
                // as it was stays what it was known to be.)
                if std::fs::read(&file).ok() != before {
                    self.goes_over(&name, Told::Ours);
                }
                for name in &done {
                    if let Some(got) = self.known(name) {
                        self.saved_has(name, &got);
                    }
                }
                let n = written.len();
                self.half = written;
                return Err(match all.len() {
                    1 => e,
                    _ => {
                        let saved = match n {
                            0 => "nothing".to_string(),
                            _ => all[..n].join(", "),
                        };
                        format!("{e}; saved: {saved}; not saved: {}", all[n..].join(", "))
                    }
                });
            }
            let text: Arc<str> = text.into();
            self.text_is(&name, text.clone());
            written.push(Written { file, text, lost });
            done.push(name);
        }
        self.sync();
        match self.never_saved().is_empty() {
            true => self.saved_as_it_is(),
            false => self.saved_but_out(),
        }
        Ok(written)
    }

    /// `name`, for a list of files.
    fn label(&self, name: &str) -> String {
        if !name.is_empty() {
            return name.to_string();
        }
        let file = self.path.file_name().unwrap_or_default();
        let file = file.to_string_lossy();
        let stem = file.strip_suffix(".scene.ron");
        stem.or_else(|| file.strip_suffix(".prefab.ron"))
            .unwrap_or(&file)
            .to_string()
    }

    /// The files have what is here, and those of the parts that are out, or
    /// broken and not written, what they have.
    fn saved_but_out(&mut self) {
        let (mut scene, mut parts) = (self.scene.clone(), self.files.shown.clone());
        for (i, name) in self.scene.parts.iter().enumerate() {
            let other = self.files.now.contains_key(name);
            if !matches!(self.files.shown[i].out, Some(Out::File)) && !other {
                continue;
            }
            let got = match other {
                true => Some(self.read(name)),
                false => self.known(name),
            };
            if let Some(got) = got {
                let (part, entities) = got.part(name);
                scene = with_part(&scene, i, entities);
                parts = with_shown(&parts, i, part);
            }
        }
        self.compare_with(&scene, &parts);
    }

    /// Another part of the level: the scene its file has, or an empty one
    /// when there is no such file (a save makes it).
    pub fn add_part(&mut self, name: &str) -> Result<(), String> {
        if let Some(why) = self.part_problem(name) {
            return Err(why);
        }
        let i = self.scene.parts.len();
        let mut names = self.scene.parts.clone();
        names.push(name.to_string());
        if refused(&self.path, &names)[i] {
            let part = refusal(&self.path, &names, i);
            return Err(match part.out {
                Some(Out::List(why)) => why,
                _ => format!("`{name}` is no part"),
            });
        }
        let got = self.read(name);
        let (part, entities) = match &got {
            Got::Scene(..) => got.part(name),
            Got::Not(What::Gone(_)) => (Shown::new(blank(name)), Vec::new()),
            Got::Not(What::Broken(_, why)) => return Err(why.clone()),
            Got::Not(What::Other(_)) => return Ok(()),
        };
        if matches!(got, Got::Not(_)) {
            // (Whatever it had when it was a part before.)
            self.text_is(name, "".into());
        }
        self.came(name, &got);
        let scene = &mut *self.scene;
        scene.parts = names;
        scene.entities.extend(marked(entities, i));
        Arc::make_mut(&mut self.files.shown).push(part);
        self.active = name.to_string();
        Ok(())
    }

    /// Why there can be no other part called `name`.
    pub fn part_problem(&self, name: &str) -> Option<String> {
        if self.is_prefab() {
            return Some("a prefab has no parts".into());
        }
        let named = part_name_problem(name);
        named.or_else(|| match self.scene.parts.iter().any(|n| n == name) {
            true => Some(format!("`{name}` is a part of this level already")),
            false if part_file(&self.path, name) == self.path => {
                Some("a level is no part of itself".into())
            }
            false if self.scene.parts.len() >= usize::from(u16::MAX) => {
                Some("a level has at most 65,535 parts".into())
            }
            false => self.other_case(name),
        })
    }

    /// A part with no file yet whose name is that of another one but for its
    /// case: where files are found without it, they would be one.
    fn other_case(&self, name: &str) -> Option<String> {
        if part_file(&self.path, name).exists() {
            return None;
        }
        let lower = name.to_lowercase();
        let mut parts = self.scene.parts.iter();
        let other = parts.find(|n| n.to_lowercase() == lower)?;
        Some(format!(
            "`{name}` and `{other}` are one file on some systems: take another name"
        ))
    }

    /// Take part `i` (from 0) and its entities off the level. Its file stays,
    /// so what it lacks would be lost: save first.
    pub fn remove_part(&mut self, i: usize) -> Result<(), String> {
        let name = self.scene.parts.get(i).cloned();
        let name = name.ok_or("no such part")?;
        let out = self.shown(i).is_none_or(|part| part.out.is_some());
        if !out && self.edited(&name) {
            return Err(format!("save first: `{name}` has edits its file lacks"));
        }
        let scene = &mut *self.scene;
        scene.parts.remove(i);
        scene.entities.retain(|e| e.part != mark(i));
        let later = scene.entities.iter_mut().filter(|e| e.part > mark(i));
        later.for_each(|e| e.part -= 1);
        let names = scene.parts.clone();
        Arc::make_mut(&mut self.files.shown).remove(i);
        // The list may have been all that was wrong with another one.
        let refused = refused(&self.path, &names);
        for (i, name) in names.iter().enumerate() {
            if refused[i] || !self.files.shown[i].refused() {
                continue;
            }
            let got = self.read(name);
            let (part, entities) = got.part(name);
            self.files.shown = with_shown(&self.files.shown, i, part);
            let scene = with_part(&self.scene, i, entities);
            *self.scene = scene;
            self.came(name, &got);
        }
        if !names.contains(&name) {
            self.away.remove(&name);
        }
        self.select_only(None);
        Ok(())
    }

    /// The entities at `paths` as roots of the file `whose` (0: the level's
    /// own); a child among them leaves its parent. They stay selected, unless
    /// that file is put away.
    pub fn move_to_part(&mut self, paths: &[Vec<usize>], whose: usize) -> Result<(), String> {
        if whose > 0 {
            self.writable(whose - 1)?;
        }
        // (An entity under another one of them goes with it.)
        let under = |p: &[usize]| paths.iter().any(|a| a.len() < p.len() && p.starts_with(a));
        let mut tops: Vec<Vec<usize>> = paths.iter().filter(|p| !under(p)).cloned().collect();
        // The children out, in the order of the tree: every root stays where
        // it is.
        tops.sort();
        let (roots, children): (Vec<_>, Vec<_>) = tops.into_iter().partition(|p| p.len() == 1);
        let mut moved = roots;
        moved.retain(|p| self.scene.get(p).is_some());
        let out = self.scene.move_to(&children, None, usize::MAX);
        moved.extend(out.unwrap_or_default());
        if moved.is_empty() {
            return Err("nothing to move: it is not there any more".into());
        }
        for path in &moved {
            if self.whose(path) != whose
                && let Some(e) = self.scene.get_mut(path)
            {
                e.part = whose as u16;
            }
        }
        self.select_many(moved);
        self.prune_selection();
        Ok(())
    }

    /// Can part `i` take entities?
    pub(crate) fn writable(&self, i: usize) -> Result<(), String> {
        let name = self.scene.parts.get(i).ok_or("no such part")?;
        match self.shown(i) {
            Some(_) => self.part_out(i).map_or(Ok(()), Err),
            None => Err(format!("part `{name}` was not read")),
        }
    }

    /// The file new roots go in, as [`Entity::part`] says it: the one picked
    /// in the Hierarchy while it is there to take them.
    pub fn active_part(&self) -> u16 {
        let at = self.scene.parts.iter().position(|n| *n == self.active);
        let at = at.filter(|i| self.writable(*i).is_ok() && !self.away.contains(&self.active));
        at.map_or(0, mark)
    }

    /// Which file the entity at `path` is in: 0 is the document's own, `i`
    /// its part `i - 1`.
    pub fn whose(&self, path: &[usize]) -> usize {
        let root = path.first().and_then(|r| self.scene.entities.get(*r));
        root.map_or(0, |e| e.part.into())
    }

    /// The parts put away, as [`Entity::part`] says them.
    pub fn away(&self) -> Vec<u16> {
        let names = self.scene.parts.iter().enumerate();
        let away = names.filter(|(_, n)| self.away.contains(*n));
        away.map(|(i, _)| mark(i)).collect()
    }

    /// Is the entity at `path` in a part that is put away?
    pub fn is_away(&self, path: &[usize]) -> bool {
        let at = self.whose(path).checked_sub(1);
        let name = at.and_then(|i| self.scene.parts.get(i));
        name.is_some_and(|n| self.away.contains(n))
    }

    /// Is `file` a part of this level that is put away?
    pub fn is_file_away(&self, file: &Path) -> bool {
        let part = self.part_at(file).filter(|_| self.path != file);
        part.is_some_and(|i| self.away.contains(&self.scene.parts[i]))
    }

    /// Put part `i` (from 0) away, or bring it back: what the views draw and
    /// pick, and nothing the files say. (It is hidden, not unloaded.)
    pub fn set_away(&mut self, i: usize, away: bool) {
        let Some(name) = self.scene.parts.get(i).cloned() else {
            return;
        };
        let changed = match away {
            true => self.away.insert(name),
            false => self.away.remove(&name),
        };
        if changed {
            self.sync();
            self.seen_otherwise();
            self.prune_selection();
        }
    }

    /// An undo or redo took the list of parts from `before` to what it is.
    /// Nobody followed the file of a part that is back: it may have something
    /// else than what is here again.
    pub(crate) fn listed_again(&mut self, before: &[String]) {
        let names = self.scene.parts.clone();
        for name in names.iter().filter(|n| !before.contains(n)) {
            let Some(i) = self.placed(name) else { continue };
            let Some(got) = self.look(name) else {
                self.is_back(name);
                continue;
            };
            let here = self.files.shown[i].out.is_none();
            if let Got::Scene(text, now) = &got
                && self.says(name, now)
            {
                let text = text.clone();
                self.text_is(name, text);
                self.saved_has(name, &got);
                continue;
            }
            self.has(name, &got, Told::No);
            if here && !matches!(got, Got::Not(What::Gone(_))) {
                let file = self.file(name).display();
                self.news.push(format!(
                    "{file} changed on disk while it was off the level, and what is here is \
                     from before: File › Revert loads the file's"
                ));
            }
        }
    }

    /// The asset groups the level needs, its parts' too.
    #[cfg(test)]
    pub fn groups(&self) -> Vec<String> {
        let of_scene = trino_asset_pipeline::groups::scene_groups(&self.scene);
        self.groups_with(&of_scene).into_owned()
    }

    /// The same, `of_scene` being those the scene as it is here needs.
    pub fn groups_with<'a>(&self, of_scene: &'a [String]) -> Cow<'a, [String]> {
        if self.scene.parts.is_empty() {
            return Cow::Borrowed(of_scene);
        }
        let mut out = of_scene.to_vec();
        self.more_groups(&mut out);
        Cow::Owned(out)
    }

    /// Those the parts' own files require.
    fn more_groups(&self, out: &mut Vec<String>) {
        for group in self.files.shown.iter().flat_map(|part| &part.own.requires) {
            if !out.contains(group) {
                out.push(group.clone());
            }
        }
    }

    /// The scene requiring what its parts' files do too.
    pub fn whole(&self) -> Cow<'_, Scene> {
        if self.scene.parts.is_empty() {
            return Cow::Borrowed(&self.scene);
        }
        let mut scene = self.scene.clone();
        self.more_groups(&mut scene.requires);
        Cow::Owned(scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISLE: &str = r#"// The isle.
(version: 17, name: "isle", parts: ["north", "south"], entities: [
    // Where the player starts.
    (name: "start"),
])"#;
    const NORTH: &str = r#"(version: 11, name: "north", entities: [
    // An old one.
    (name: "tower", children: [(name: "bell")]),
])"#;
    const SOUTH: &str = r#"(version: 11, name: "south", requires: ["boot", "sea"], entities: [
    (name: "pier"),
    (name: "boat"),
])"#;

    struct Isle {
        dir: tempfile::TempDir,
        doc: Doc,
    }

    impl Isle {
        fn new() -> Isle {
            let dir = tempfile::tempdir().unwrap();
            for (name, text) in [("isle", ISLE), ("north", NORTH), ("south", SOUTH)] {
                std::fs::write(dir.path().join(format!("{name}.scene.ron")), text).unwrap();
            }
            let doc = Doc::open(dir.path().join("isle.scene.ron"), ISLE.into()).unwrap();
            Isle { dir, doc }
        }

        fn file(&self, name: &str) -> PathBuf {
            self.dir.path().join(format!("{name}.scene.ron"))
        }

        fn text(&self, name: &str) -> String {
            std::fs::read_to_string(self.file(name)).unwrap()
        }

        /// Somebody else writes a file; the document is told.
        fn outside(&mut self, name: &str, text: &str) -> Result<(), String> {
            std::fs::write(self.file(name), text).unwrap();
            match self.doc.outside(&self.file(name)) {
                Outside::Read | Outside::Same => Ok(()),
                Outside::Left(why) | Outside::Broken(why) => Err(why),
                Outside::Gone => panic!("{name} was just written"),
            }
        }

        /// The files a save wrote.
        fn save(&mut self) -> Vec<String> {
            let written = self.doc.save(Saving::Asked).unwrap();
            for w in &written {
                assert_eq!(*w.text, *std::fs::read_to_string(&w.file).unwrap());
            }
            assert!(!self.doc.dirty());
            assert!(
                self.doc.save(Saving::Asked).unwrap().is_empty(),
                "nothing left to write"
            );
            names(written.into_iter().map(|w| w.file))
        }

        fn unsaved(&self) -> Vec<String> {
            names(self.doc.unsaved())
        }

        /// The entities, each root with the number of its file.
        fn roots(&self) -> Vec<(u16, &str)> {
            let roots = self.doc.scene.entities.iter();
            roots.map(|e| (e.part, &*e.name)).collect()
        }

        fn at(&self, name: &str) -> Vec<usize> {
            let mut out = None;
            let look = |path: &[usize], e: &Entity| {
                if e.name == name {
                    out = Some(path.to_vec());
                }
            };
            self.doc.scene.walk(look);
            out.unwrap_or_else(|| panic!("no `{name}`"))
        }

        fn push(&mut self, name: &str, part: u16) {
            let mut e = Entity::new(name);
            e.part = part;
            self.doc.scene.insert(None, e).unwrap();
            self.doc.commit(true);
        }

        fn nudge(&mut self, name: &str) {
            let at = self.at(name);
            self.doc.scene.get_mut(&at).unwrap().transform.pos[0] += 1.0;
            self.doc.commit(true);
        }
    }

    fn names(files: impl IntoIterator<Item = PathBuf>) -> Vec<String> {
        let name = |f: PathBuf| crate::scenes::stem(&f);
        files.into_iter().map(name).collect()
    }

    #[test]
    fn a_save_writes_the_files_that_changed() {
        let mut isle = Isle::new();
        let all = [(0, "start"), (1, "tower"), (2, "pier"), (2, "boat")];
        assert_eq!(isle.roots(), all);
        assert!(!isle.doc.dirty() && isle.unsaved().is_empty());
        assert!(isle.doc.save(Saving::Asked).unwrap().is_empty());

        isle.nudge("bell");
        assert_eq!(isle.unsaved(), ["north"]);
        assert!(isle.doc.edited("north") && !isle.doc.edited(OWN));
        assert_eq!(isle.save(), ["north"]);
        assert_eq!(
            (isle.text("isle"), isle.text("south")),
            (ISLE.into(), SOUTH.into())
        );
        assert!(isle.text("north").contains("// An old one."));

        isle.doc.scene.environment_mut().camera.eye[0] += 1.0;
        assert_eq!(isle.save(), ["isle"]);
        assert!(isle.text("isle").contains("// Where the player starts."));
        isle.nudge("start");
        isle.nudge("boat");
        assert_eq!(
            isle.save(),
            ["south", "isle"],
            "the list after what it lists"
        );
        // The whole is what is on disk.
        let level = Level::load(&isle.file("isle")).unwrap();
        assert_eq!(level.scene, *isle.doc.scene);
        assert_eq!(level.flat(), isle.doc.flat().unwrap());
        // Undone after a save: that file has something to save again.
        assert!(isle.doc.undo());
        assert_eq!(isle.unsaved(), ["south"]);
    }

    #[test]
    fn a_file_changed_outside_is_read_beside_the_unsaved_edits_of_another() {
        let mut isle = Isle::new();
        isle.nudge("boat");
        let taller = NORTH.replace("tower", "beacon");
        isle.outside("north", &taller).unwrap();
        assert_eq!(isle.roots()[1], (1, "beacon"));
        assert_eq!(isle.at("boat"), [3]);
        assert_eq!(isle.unsaved(), ["south"], "read, and still not saved");
        // The level's own file as well: its parts stay as they are here.
        let own = ISLE.replace("start", "gate");
        isle.outside("isle", &own).unwrap();
        assert_eq!(isle.roots()[0], (0, "gate"));
        assert_eq!(isle.unsaved(), ["south"]);
        assert_eq!(isle.save(), ["south"]);
        assert_eq!((isle.text("isle"), isle.text("north")), (own, taller));
        // Three steps: the two reads and the edit.
        assert!(isle.doc.undo() && isle.doc.undo() && isle.doc.undo());
        assert_eq!(
            (isle.roots()[0], isle.roots()[1]),
            ((0, "start"), (1, "tower"))
        );
        assert!(!isle.doc.can_undo());

        // A text that is no scene changes nothing here; the document is not
        // what is on disk, says so, and goes over neither.
        let mut isle = Isle::new();
        let e = isle.outside("north", "(version: 11, nam").unwrap_err();
        assert!(e.contains("north"), "{e}");
        assert!(isle.doc.dirty() && isle.unsaved().is_empty());
        assert!(isle.outside("isle", "(").is_err());
        assert_eq!(isle.roots()[1], (1, "tower"));
        // With no edit in them there is nothing to write, and it is said.
        assert!(isle.doc.dirty() && isle.unsaved().is_empty());
        assert!(isle.doc.save(Saving::Asked).unwrap().is_empty());
        let why = isle.doc.never_saved().join("; ");
        assert!(why.contains("north") && why.contains("isle"), "{why}");
        assert_eq!(isle.text("north"), "(version: 11, nam");
        assert_eq!(isle.text("isle"), "(");
        // Mended to what they had, there is nothing to save.
        isle.outside("isle", ISLE).unwrap();
        assert_eq!(isle.doc.never_saved().len(), 1);
        isle.outside("north", NORTH).unwrap();
        assert!(!isle.doc.dirty());
    }

    #[test]
    fn the_list_of_parts_changes_outside() {
        let mut isle = Isle::new();
        isle.nudge("boat");
        std::fs::write(isle.file("east"), NORTH.replace("tower", "mill")).unwrap();
        let own = ISLE.replace(r#""north", "south""#, r#""south", "east""#);
        isle.outside("isle", &own).unwrap();
        let all = [(0, "start"), (1, "pier"), (1, "boat"), (2, "mill")];
        assert_eq!(isle.roots(), all);
        assert_eq!(isle.unsaved(), ["south"]);
        assert_eq!(isle.save(), ["south"]);
        assert_eq!(isle.text("north"), NORTH);
    }

    #[test]
    fn a_broken_part_says_why_and_is_never_written() {
        let mut isle = Isle::new();
        std::fs::write(isle.file("north"), "(oops").unwrap();
        let mut doc = Doc::open(isle.file("isle"), ISLE.into()).unwrap();
        std::mem::swap(&mut isle.doc, &mut doc);
        assert_eq!(isle.roots(), [(0, "start"), (2, "pier"), (2, "boat")]);
        let why = isle.doc.broken_parts();
        assert_eq!(why.len(), 1);
        assert!(why[0].contains("north"), "{why:?}");
        assert!(isle.doc.flat().unwrap_err().contains("north"));
        // Nothing goes in it.
        isle.doc.active = "north".into();
        assert_eq!(isle.doc.active_part(), 0);
        let start = isle.at("start");
        assert!(isle.doc.move_to_part(&[start], 1).is_err());
        isle.nudge("start");
        isle.nudge("pier");
        assert_eq!(isle.save(), ["south", "isle"]);
        assert_eq!(isle.text("north"), "(oops");
        // Mended, it is there; nothing else to save.
        isle.outside("north", NORTH).unwrap();
        assert_eq!(isle.roots()[1..3], [(1, "tower"), (2, "pier")]);
        assert!(isle.doc.broken_parts().is_empty() && !isle.doc.dirty());
    }

    #[test]
    fn entities_go_from_file_to_file() {
        let mut isle = Isle::new();
        let paths = [isle.at("bell"), isle.at("start"), isle.at("boat")];
        isle.doc.move_to_part(&paths, 2).unwrap();
        isle.doc.commit(true);
        let of = |isle: &Isle, name: &str| isle.doc.whose(&isle.at(name));
        let now = ["start", "tower", "pier", "boat", "bell"].map(|n| of(&isle, n));
        assert_eq!(now, [2, 1, 2, 2, 2]);
        assert_eq!(isle.at("bell").len(), 1, "a root now");
        let mut selected = isle.doc.selection();
        selected.sort();
        let mut moved = ["bell", "start", "boat"].map(|n| isle.at(n));
        moved.sort();
        assert_eq!(selected, moved);
        assert_eq!(isle.save(), ["north", "south", "isle"]);
        for (file, name) in [("south", "start"), ("south", "bell")] {
            assert!(isle.text(file).contains(name), "{file} {name}");
        }
        assert!(!isle.text("isle").contains(r#"name: "start""#));
        assert!(isle.doc.undo());
        let now = ["start", "bell"].map(|n| of(&isle, n));
        assert_eq!(now, [0, 1], "one step");
        assert!(isle.doc.move_to_part(&[vec![0]], 3).is_err());

        // Two children of one parent: taking one out is not taking the other's
        // place in the list.
        let tower = isle.at("tower");
        let tower = isle.doc.scene.get_mut(&tower).unwrap();
        tower
            .children
            .extend([Entity::new("rope"), Entity::new("beam")]);
        isle.doc.commit(true);
        let paths = [isle.at("bell"), isle.at("rope")];
        isle.doc.move_to_part(&paths, 2).unwrap();
        let now = ["bell", "rope", "beam"].map(|n| of(&isle, n));
        assert_eq!(now, [2, 2, 1]);
        assert_eq!(isle.at("beam").len(), 2, "it stays where it was");
        isle.doc.commit(true);
        assert!(isle.doc.undo());

        // A parent among them takes its children along.
        let paths = [isle.at("tower"), isle.at("bell")];
        isle.doc.move_to_part(&paths, 0).unwrap();
        assert_eq!(isle.at("bell").len(), 2);
        assert_eq!(isle.doc.whose(&isle.at("bell")), 0);
    }

    #[test]
    fn a_part_put_away_is_not_shown_and_not_lost() {
        let mut isle = Isle::new();
        isle.nudge("bell");
        isle.doc.active = "north".into();
        assert_eq!(isle.doc.active_part(), 1);
        let (bell, pier) = (isle.at("bell"), isle.at("pier"));
        isle.doc.select_many(vec![bell.clone(), pier.clone()]);
        let rev = isle.doc.rev();
        isle.doc.set_away(0, true);
        assert_ne!(isle.doc.rev(), rev, "the views look again");
        assert_eq!(isle.doc.away(), [1]);
        assert!(isle.doc.is_away(&bell) && !isle.doc.is_away(&pier));
        assert_eq!(isle.doc.selection(), std::slice::from_ref(&pier));
        assert_eq!(isle.doc.active_part(), 0, "it takes no new entity");
        // The active entity stays the active one when another goes.
        isle.doc.set_away(0, false);
        isle.doc.select_many(vec![pier.clone(), bell.clone()]);
        isle.doc.set_away(0, true);
        assert_eq!(isle.doc.selection(), std::slice::from_ref(&pier));
        assert_eq!(isle.unsaved(), ["north"], "nothing the files say");
        // What was edited in it is saved with the rest, and the bake has it.
        let flat = isle.doc.flat().unwrap();
        assert!(flat.entities.iter().any(|e| e.name == "tower"));
        assert_eq!(isle.save(), ["north"]);
        // By its name: another before it in the list changes nothing.
        let own = ISLE.replace(r#""north", "south""#, r#""south", "north""#);
        isle.outside("isle", &own).unwrap();
        assert_eq!(isle.doc.away(), [2]);
        isle.doc.set_away(1, false);
        assert!(isle.doc.away().is_empty());
        assert_eq!(isle.doc.active_part(), 2);
    }

    #[test]
    fn a_part_is_added_and_taken_off() {
        let mut isle = Isle::new();
        for (name, why) in [
            ("north", "already"),
            ("isle", "itself"),
            ("../x", "folder"),
            ("", "folder"),
        ] {
            let said = isle.doc.add_part(name).unwrap_err();
            assert!(said.contains(why), "{name}: {said}");
            // (The dialog says it while the name is typed.)
            assert_eq!(isle.doc.part_problem(name), Some(said));
        }
        assert!(!isle.doc.dirty());
        isle.doc.add_part("caves/deep").unwrap();
        isle.doc.commit(true);
        assert_eq!(isle.doc.active_part(), 3, "new entities go there");
        isle.push("bat", 3);
        assert!(!isle.file("caves/deep").exists(), "not before the save");
        assert!(isle.doc.remove_part(2).unwrap_err().contains("save first"));
        assert_eq!(isle.save(), ["deep", "isle"]);
        let deep = Scene::from_ron(&isle.text("caves/deep")).unwrap();
        assert_eq!((&*deep.name, &*deep.entities[0].name), ("deep", "bat"));

        // Off the list: the others keep their files, and it keeps its own.
        isle.doc.remove_part(0).unwrap();
        isle.doc.commit(true);
        let all = [(0, "start"), (1, "pier"), (1, "boat"), (2, "bat")];
        assert_eq!(isle.roots(), all);
        assert_eq!(isle.save(), ["isle"]);
        assert_eq!(isle.text("north"), NORTH);
        // Changed while nobody followed it: undone, that is said, and it is
        // written over only by whoever saves twice.
        let gong = NORTH.replace("bell", "gong");
        std::fs::write(isle.file("north"), &gong).unwrap();
        assert!(isle.doc.undo());
        assert_eq!(isle.roots()[1], (1, "tower"));
        assert_eq!(isle.doc.news.len(), 1, "{:?}", isle.doc.news);
        assert_eq!(isle.unsaved(), ["north", "isle"]);
        let why = isle.doc.save(Saving::Asked).unwrap_err();
        assert!(why.contains("north") && why.contains("Save again"), "{why}");
        assert_eq!(isle.text("north"), gong);
        assert_eq!(isle.save(), ["north", "isle"]);
        assert!(isle.text("north").contains("bell"));

        // One that is there joins with what it has.
        std::fs::write(isle.file("east"), NORTH.replace("tower", "mill")).unwrap();
        isle.doc.add_part("east").unwrap();
        assert_eq!(*isle.roots().last().unwrap(), (4, "mill"));
        assert_eq!(isle.save(), ["isle"]);
        std::fs::write(isle.file("west"), "(").unwrap();
        assert!(isle.doc.add_part("west").is_err());
        assert_eq!(isle.doc.scene.parts.len(), 4);
    }

    /// The first save of a level makes the files of its parts, one with no
    /// entity too.
    #[test]
    fn a_file_that_is_gone_is_written_again() {
        let mut isle = Isle::new();
        isle.doc.add_part("empty").unwrap();
        std::fs::remove_file(isle.file("south")).unwrap();
        isle.nudge("bell");
        let mut wrote = isle.save();
        wrote.sort();
        assert_eq!(wrote, ["empty", "isle", "north", "south"]);
        assert_eq!(isle.text("south"), SOUTH);
        assert!(Level::load(&isle.file("isle")).is_ok());
    }

    #[test]
    fn kept_edits_come_back_to_their_file() {
        let mut isle = Isle::new();
        let mut kept = Scene::from_ron(NORTH).unwrap();
        kept.entities.push(Entity::new("flag"));
        isle.doc.recover_file(Some("north"), kept).unwrap();
        let all = [
            (0, "start"),
            (1, "tower"),
            (1, "flag"),
            (2, "pier"),
            (2, "boat"),
        ];
        assert_eq!(isle.roots(), all);
        assert_eq!(isle.unsaved(), ["north"]);
        let mut own = Scene::from_ron(ISLE).unwrap();
        own.entities[0].name = "gate".into();
        isle.doc.recover_file(None, own).unwrap();
        assert_eq!(isle.roots()[0], (0, "gate"));
        assert_eq!(isle.roots()[2], (1, "flag"), "the other recovery stays");
        assert_eq!(isle.save(), ["north", "isle"]);
        assert!(isle.text("north").contains("// An old one."));
        assert!(isle.doc.undo() && isle.doc.undo());
        assert_eq!(isle.roots()[0], (0, "start"));
        assert!(!isle.doc.can_undo());
        let lost = isle.doc.recover_file(Some("east"), Scene::new("east"));
        assert!(lost.unwrap_err().contains("east"));
    }

    #[test]
    fn revert_reads_every_file() {
        let mut isle = Isle::new();
        isle.nudge("start");
        isle.nudge("bell");
        std::fs::write(isle.file("south"), SOUTH.replace("boat", "raft")).unwrap();
        isle.doc.revert(ISLE.into()).unwrap();
        let all = [(0, "start"), (1, "tower"), (2, "pier"), (2, "raft")];
        assert_eq!(isle.roots(), all);
        assert!(!isle.doc.dirty());
        assert!(isle.doc.undo(), "an undoable step");
        assert_eq!(isle.unsaved(), ["north", "south", "isle"]);
    }

    /// What a check of the files says of one of them is found in the level.
    #[test]
    fn a_root_of_a_file_is_found_in_the_level() {
        let isle = Isle::new();
        let of = |name: &str, at| isle.doc.root_of(&isle.file(name), at);
        assert_eq!(of("isle", 0), Some(0));
        assert_eq!((of("north", 0), of("north", 1)), (Some(1), None));
        assert_eq!((of("south", 0), of("south", 1)), (Some(2), Some(3)));
        assert_eq!(of("east", 0), None);
        for (root, (name, at)) in [("isle", 0), ("north", 0), ("south", 0), ("south", 1)]
            .into_iter()
            .enumerate()
        {
            let file = isle.file(name);
            assert_eq!(isle.doc.in_file(&[root, 7]), (&*file, vec![at, 7]));
        }
        assert_eq!(isle.doc.groups(), ["boot", "sea"]);
        assert_eq!(isle.doc.whole().requires, ["boot", "sea"]);
    }

    const MARKS: &str = "<<<<<<< ours\n(version: 11, name: \"north\", entities: [";

    impl Isle {
        /// The level opened with other texts in its files.
        fn with(files: &[(&str, &str)]) -> Isle {
            let mut isle = Isle::new();
            for (name, text) in files {
                std::fs::write(isle.file(name), text).unwrap();
            }
            isle.doc = Doc::open(isle.file("isle"), isle.text("isle")).unwrap();
            isle
        }

        fn x_on_disk(&self, file: &str, root: usize) -> f32 {
            let scene = Scene::from_ron(&self.text(file)).unwrap();
            scene.entities[root].transform.pos[0]
        }
    }

    const ROOTS: [(u16, &str); 4] = [(0, "start"), (1, "tower"), (2, "pier"), (2, "boat")];

    /// What a merge of two branches leaves: the first is the part, wherever the
    /// list comes from, and what is wrong with the second is wrong with the
    /// list.
    #[test]
    fn a_name_twice_in_the_list_is_one_part() {
        let twice = ISLE.replace(r#""south"]"#, r#""south", "north"]"#);
        for reloaded in [false, true] {
            let mut isle = match reloaded {
                true => Isle::new(),
                false => Isle::with(&[("isle", &twice)]),
            };
            isle.outside("isle", &twice).unwrap();
            assert_eq!(isle.roots(), ROOTS, "read once");
            let why = isle.doc.broken_parts();
            assert!(why.len() == 1 && why[0].contains("twice"), "{why:?}");
            assert!(isle.doc.part_out(0).is_none() && isle.doc.part_out(2).is_some());
            isle.nudge("tower");
            assert_eq!(isle.unsaved(), ["north"]);
            assert_eq!(isle.save(), ["north"]);
            isle.nudge("boat");
            assert_eq!(isle.save(), ["south"]);
            assert_eq!(isle.x_on_disk("north", 0), 1.0, "not the other copy");
            // The list is mended, with an edit in the part.
            isle.nudge("tower");
            isle.outside("isle", ISLE).unwrap();
            assert!(isle.doc.broken_parts().is_empty());
            assert_eq!(isle.save(), ["north"]);
            assert_eq!(isle.x_on_disk("north", 0), 2.0);
        }
        // Either row taken off, the other is the part.
        let mut isle = Isle::with(&[("isle", &twice)]);
        isle.doc.remove_part(0).unwrap();
        isle.doc.commit(true);
        assert!(isle.doc.broken_parts().is_empty());
        let all = [(0, "start"), (1, "pier"), (1, "boat"), (2, "tower")];
        assert_eq!(isle.roots(), all);
        isle.nudge("tower");
        assert_eq!(isle.save(), ["north", "isle"]);
        assert!(isle.doc.undo() && isle.doc.undo());
        assert_eq!(isle.roots(), ROOTS);
        isle.doc.remove_part(2).unwrap();
        assert!(isle.doc.broken_parts().is_empty());
        assert_eq!(isle.roots(), ROOTS);
    }

    /// A level that lists itself has no copy of itself, by its own name or by
    /// that of a link to it.
    #[test]
    fn a_level_that_lists_itself_is_not_in_itself() {
        let mut isle = Isle::new();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(isle.file("isle"), isle.file("mirror")).unwrap();
            let why = isle.doc.add_part("mirror").unwrap_err();
            assert!(why.contains("itself"), "{why}");
            std::os::unix::fs::symlink(isle.file("north"), isle.file("also")).unwrap();
            let why = isle.doc.add_part("also").unwrap_err();
            assert!(why.contains("twice"), "{why}");
            assert!(!isle.doc.dirty());
        }
        let own = ISLE.replace(r#""south"]"#, r#""south", "isle"]"#);
        isle.outside("isle", &own).unwrap();
        assert_eq!(isle.roots(), ROOTS);
        let why = isle.doc.broken_parts();
        assert!(why.len() == 1 && why[0].contains("itself"), "{why:?}");
        isle.nudge("start");
        assert_eq!(isle.save(), ["isle"]);
    }

    /// A revert over a file that broke, or is gone, and an undo: the edits are
    /// here and on no disk, and the document says so until they are.
    #[test]
    fn edits_brought_back_over_a_broken_file_stay_unsaved() {
        for gone in [false, true] {
            let mut isle = Isle::new();
            isle.nudge("tower");
            match gone {
                true => std::fs::remove_file(isle.file("north")).unwrap(),
                false => std::fs::write(isle.file("north"), MARKS).unwrap(),
            }
            isle.doc.revert(ISLE.into()).unwrap();
            assert_eq!(isle.doc.broken_parts().len(), 1);
            assert!(!isle.doc.dirty(), "shown as it is");
            assert!(isle.doc.undo());
            assert_eq!(isle.unsaved(), ["north"]);
            isle.nudge("boat");
            if !gone {
                for _ in 0..2 {
                    let why = isle.doc.save(Saving::Asked).unwrap_err();
                    assert!(why.contains("north") && why.contains("mend it"), "{why}");
                }
                assert_eq!(isle.text("north"), MARKS);
                assert_eq!(isle.text("south"), SOUTH, "all of them or none");
                assert_eq!(isle.unsaved(), ["north", "south"]);
                std::fs::remove_file(isle.file("north")).unwrap();
            }
            assert_eq!(isle.save(), ["north", "south"]);
            assert_eq!(isle.x_on_disk("north", 0), 1.0);
            assert!(isle.text("north").contains("// An old one."));
        }
    }

    /// The copy of a dead editor, brought back over the file it was broken by,
    /// is saved over it; undone, the file is broken still, and left alone.
    #[test]
    fn a_recovery_undone_leaves_the_broken_file_alone() {
        let mut isle = Isle::with(&[("north", MARKS)]);
        let kept = || Scene::from_ron(&NORTH.replace("tower", "mill")).unwrap();
        isle.doc.recover_file(Some("north"), kept()).unwrap();
        assert_eq!(isle.roots()[1], (1, "mill"));
        assert_eq!(isle.unsaved(), ["north"]);
        assert!(isle.doc.undo());
        assert!(!isle.doc.dirty());
        assert_eq!(isle.doc.broken_parts().len(), 1);
        isle.nudge("boat");
        assert_eq!(isle.save(), ["south"]);
        assert_eq!(isle.text("north"), MARKS);
        isle.doc.recover_file(Some("north"), kept()).unwrap();
        assert_eq!(isle.save(), ["north"]);
        assert!(isle.text("north").contains("mill"));
    }

    /// An undo past the mending of a file: what it has is not here, no save
    /// writes it, and the document says that it does not show it.
    #[test]
    fn a_mended_file_undone_is_not_written_empty() {
        let mut isle = Isle::with(&[("north", MARKS)]);
        isle.outside("north", NORTH).unwrap();
        assert_eq!(isle.roots(), ROOTS);
        assert!(isle.doc.undo());
        assert!(isle.doc.dirty() && isle.unsaved().is_empty());
        let why = isle.doc.never_saved();
        assert!(why.len() == 1 && why[0].contains("mended"), "{why:?}");
        isle.nudge("boat");
        let written = isle.doc.save(Saving::Asked).unwrap();
        assert_eq!(names(written.into_iter().map(|w| w.file)), ["south"]);
        assert_eq!(isle.text("north"), NORTH);
        assert!(isle.doc.dirty(), "north is not what is shown");
        let own = isle.text("isle");
        isle.doc.revert(own).unwrap();
        assert_eq!(isle.roots(), ROOTS);
        assert!(!isle.doc.dirty());
        // By a redo too.
        let mut isle = Isle::with(&[("north", MARKS)]);
        isle.outside("north", NORTH).unwrap();
        assert!(isle.doc.undo() && isle.doc.redo());
        assert_eq!(isle.roots(), ROOTS);
        assert!(!isle.doc.dirty() && isle.doc.broken_parts().is_empty());
    }

    /// A part a redo brings back, made by somebody else meanwhile.
    #[test]
    fn a_new_part_redone_goes_over_nobodys_file() {
        let mut isle = Isle::new();
        isle.doc.add_part("caves").unwrap();
        isle.doc.commit(true);
        assert!(isle.doc.undo());
        let theirs = NORTH.replace("tower", "lair");
        std::fs::write(isle.file("caves"), &theirs).unwrap();
        assert!(isle.doc.redo());
        assert_eq!(isle.doc.news.len(), 1);
        assert_eq!(isle.unsaved(), ["caves", "isle"]);
        assert!(isle.doc.save(Saving::Asked).is_err());
        assert_eq!(isle.text("caves"), theirs);
        assert_eq!(isle.text("isle"), ISLE);
        // An event for the text that is known: a save goes over it only from
        // when somebody was told that it does.
        let mut other = Isle::new();
        other.doc.add_part("caves").unwrap();
        other.push("bat", 3);
        assert!(other.doc.undo());
        std::fs::write(other.file("caves"), &theirs).unwrap();
        assert!(other.doc.redo());
        let caves = other.file("caves");
        assert!(matches!(other.doc.outside(&caves), Outside::Left(_)));
        assert_eq!(other.doc.outside(&caves), Outside::Same, "once");
        assert_eq!(other.save(), ["caves", "isle"]);
        // The same part taken off and added again reads it.
        assert!(isle.doc.undo());
        isle.doc.add_part("caves").unwrap();
        assert_eq!(*isle.roots().last().unwrap(), (3, "lair"));
        assert_eq!(isle.save(), ["isle"]);
    }

    /// What the list drops outside is not dropped here with edits in it.
    #[test]
    fn a_list_without_a_part_that_has_edits_is_not_read() {
        let mut isle = Isle::new();
        isle.nudge("bell");
        let own = ISLE.replace(r#""north", "#, "");
        let why = isle.outside("isle", &own).unwrap_err();
        assert!(why.contains("`north`"), "{why}");
        assert_eq!(isle.roots(), ROOTS);
        assert_eq!(isle.unsaved(), ["north", "isle"]);
        assert_eq!(isle.save(), ["north", "isle"], "as it was told");
        assert!(isle.text("isle").contains("north"));
        // With none it is.
        isle.outside("isle", &own).unwrap();
        assert_eq!(isle.roots()[1], (1, "pier"));
    }

    /// A save keeps the edits somebody was told of, and only while they are
    /// here: undone, there is nothing to keep.
    #[test]
    fn a_change_outside_is_written_over_for_edits_only() {
        let theirs = NORTH.replace("tower", "beacon");
        let mut isle = Isle::new();
        isle.nudge("bell");
        assert!(isle.outside("north", &theirs).is_err());
        assert_eq!(isle.save(), ["north"]);
        assert!(isle.text("north").contains("tower"));

        let mut isle = Isle::new();
        isle.nudge("bell");
        assert!(isle.outside("north", &theirs).is_err());
        assert!(isle.doc.undo());
        assert_eq!(isle.unsaved(), ["north"], "what is here is not on disk");
        let why = isle.doc.save(Saving::Asked).unwrap_err();
        assert!(why.contains("Save again"), "{why}");
        assert_eq!(isle.text("north"), theirs);
        // Told again, with nothing here to lose: read.
        assert_eq!(isle.doc.outside(&isle.file("north")), Outside::Read);
        assert_eq!(isle.roots()[1], (1, "beacon"));
        assert!(!isle.doc.dirty());

        // Before anybody was told, a save looks for itself.
        std::fs::write(isle.file("north"), NORTH).unwrap();
        isle.nudge("bell");
        assert!(isle.doc.save(Saving::Asked).is_err());
        assert_eq!(isle.text("north"), NORTH);
        // The same edit in both is no edit.
        let mut isle = Isle::new();
        isle.nudge("tower");
        let mut same = Scene::from_ron(NORTH).unwrap();
        same.entities[0].transform.pos[0] = 1.0;
        isle.outside("north", &same.to_ron()).unwrap();
        assert!(!isle.doc.dirty());
    }

    /// The first files of a save that ends in the middle are saved, and the
    /// document knows which.
    #[test]
    #[cfg(unix)]
    fn a_save_that_ends_in_the_middle_says_what_is_left() {
        let mut isle = Isle::new();
        let read_only = |isle: &Isle, on: bool| {
            let mut may = std::fs::metadata(isle.file("south")).unwrap().permissions();
            may.set_readonly(on);
            std::fs::set_permissions(isle.file("south"), may).unwrap();
        };
        isle.nudge("tower");
        isle.nudge("boat");
        read_only(&isle, true);
        if std::fs::OpenOptions::new()
            .write(true)
            .open(isle.file("south"))
            .is_ok()
        {
            return; // (Nothing is read-only for root.)
        }
        let why = isle.doc.save(Saving::Asked).unwrap_err();
        assert!(why.contains("south"), "{why}");
        assert_eq!(isle.x_on_disk("north", 0), 1.0);
        assert_eq!(isle.unsaved(), ["south"]);
        assert!(isle.doc.undo() && isle.doc.undo());
        assert_eq!(isle.unsaved(), ["north"], "it has the edit");
        read_only(&isle, false);
        assert_eq!(isle.save(), ["north"]);
        assert_eq!(isle.x_on_disk("north", 0), 0.0);
    }

    /// A write that changes nothing on disk leaves what was known of the file:
    /// another program's text there is still another program's.
    #[test]
    #[cfg(unix)]
    fn a_save_that_writes_nothing_keeps_what_was_known() {
        let mut isle = Isle::new();
        isle.nudge("bell");
        let theirs = NORTH.replace("bell", "gong");
        assert!(isle.outside("north", &theirs).is_err());
        let read_only = |isle: &Isle, on: bool| {
            let mut may = std::fs::metadata(isle.file("north")).unwrap().permissions();
            may.set_readonly(on);
            std::fs::set_permissions(isle.file("north"), may).unwrap();
        };
        read_only(&isle, true);
        if std::fs::OpenOptions::new()
            .write(true)
            .open(isle.file("north"))
            .is_ok()
        {
            return; // (Nothing is read-only for root.)
        }
        let why = isle.doc.save(Saving::Asked).unwrap_err();
        assert!(why.contains("cannot write"), "{why}");
        read_only(&isle, false);
        assert!(isle.doc.undo());
        let why = isle.doc.save(Saving::OnTheWay).unwrap_err();
        assert!(why.contains("another program's changes"), "{why}");
        assert_eq!(isle.text("north"), theirs);
    }

    /// A file that its own save left half written is the editor's to write
    /// whole again: with the edit undone too, and by a save on the way.
    #[test]
    fn a_file_cut_by_its_own_save_is_written_again() {
        let mut isle = Isle::new();
        isle.nudge("tower");
        CUT.set(Some(20));
        assert!(isle.doc.save(Saving::Asked).is_err());
        assert_eq!(isle.text("north"), NORTH[..20]);
        assert!(isle.doc.undo());
        assert!(isle.doc.dirty() && isle.doc.never_saved().is_empty());
        assert_eq!(isle.unsaved(), ["north"]);
        let written = isle.doc.save(Saving::OnTheWay).unwrap();
        assert_eq!(written.len(), 1);
        assert_eq!(isle.text("north"), NORTH);
        assert!(!isle.doc.dirty());
    }

    /// A file that broke with no word of it is found by the save: it stays
    /// out, and the document does not call itself saved.
    #[test]
    fn a_save_finds_a_file_that_broke_without_news() {
        let mut isle = Isle::new();
        std::fs::write(isle.file("north"), "<<<<<<< ours").unwrap();
        isle.nudge("boat");
        let written = isle.doc.save(Saving::Asked).unwrap();
        assert_eq!(names(written.into_iter().map(|w| w.file)), ["south"]);
        assert_eq!(isle.text("north"), "<<<<<<< ours");
        assert!(isle.doc.dirty());
        let never = isle.doc.never_saved().join("; ");
        assert!(never.contains("north"), "{never}");
    }

    /// The same content in another layout is refused as that: nothing is
    /// there that is not shown.
    #[test]
    fn another_layout_is_not_called_other_changes() {
        let mut isle = Isle::new();
        isle.nudge("tower");
        let mut same = Scene::from_ron(NORTH).unwrap();
        same.entities[0].transform.pos[0] = 1.0;
        std::fs::write(isle.file("north"), same.to_ron()).unwrap();
        let why = isle.doc.save(Saving::OnTheWay).unwrap_err();
        assert!(why.contains("another layout"), "{why}");
        assert!(!why.contains("not in what is shown"), "{why}");
        isle.doc.save(Saving::Asked).unwrap();
        assert!(!isle.doc.dirty());
    }

    /// What is unsaved while roots change their file or their order between
    /// files is what the files say. (The document checks it against a
    /// comparison of everything at each edit.)
    #[test]
    fn unsaved_follows_a_root_from_file_to_file() {
        let mut isle = Isle::new();
        // Another order between the files, then an edit taken back by hand.
        let tower = isle.at("tower");
        isle.doc.scene.reparent(&tower, None);
        isle.doc.commit(true);
        assert!(!isle.doc.dirty());
        let at = isle.at("boat");
        for (x, unsaved) in [(1.0, true), (0.0, false), (2.0, true), (0.0, false)] {
            isle.doc.scene.get_mut(&at).unwrap().transform.pos[0] = x;
            isle.doc.commit(true);
            assert_eq!(isle.doc.dirty(), unsaved, "{x}");
        }
        // A root in another file: the files have other numbers of roots.
        let at = isle.at("boat");
        for (part, x, unsaved) in [
            (1, 0.0, true),
            (1, 3.0, true),
            (2, 3.0, true),
            (2, 0.0, false),
        ] {
            let e = isle.doc.scene.get_mut(&at).unwrap();
            (e.part, e.transform.pos[0]) = (part, x);
            isle.doc.commit(true);
            assert_eq!(isle.doc.dirty(), unsaved, "{part} {x}");
        }
    }

    /// The order between the roots of two files is in neither: another one is
    /// an undo step, and nothing to save.
    #[test]
    fn an_order_no_file_has_is_not_unsaved() {
        let mut isle = Isle::new();
        let tower = isle.at("tower");
        isle.doc.scene.reparent(&tower, None);
        isle.doc.commit(true);
        assert_eq!(isle.roots()[3], (1, "tower"));
        assert!(isle.doc.can_undo() && !isle.doc.dirty());
        isle.nudge("tower");
        assert_eq!(isle.unsaved(), ["north"]);
        assert!(isle.doc.undo() && !isle.doc.dirty());
        // The order in a file is in it.
        let pier = isle.at("pier");
        isle.doc.scene.reparent(&pier, None);
        isle.doc.commit(true);
        assert_eq!(isle.unsaved(), ["south"]);
        // A child that becomes a root stays in its file.
        let bell = isle.at("bell");
        isle.doc.scene.reparent(&bell, None);
        assert_eq!(isle.doc.whose(&isle.at("bell")), 1);
        assert_eq!(isle.save(), ["north", "south"]);
    }

    /// A part that is a link is the file it leads to: a change of that one is
    /// read, and a save goes through the link.
    #[test]
    #[cfg(unix)]
    fn a_part_that_is_a_link_follows_its_file() {
        let mut isle = Isle::new();
        let real = isle.dir.path().join("shared/rocks.scene.ron");
        std::fs::create_dir(real.parent().unwrap()).unwrap();
        std::fs::rename(isle.file("north"), &real).unwrap();
        std::os::unix::fs::symlink(&real, isle.file("north")).unwrap();
        isle.doc = Doc::open(isle.file("isle"), ISLE.into()).unwrap();
        let real = std::fs::canonicalize(real).unwrap();
        assert!(isle.doc.holds(&real) && isle.doc.holds(&isle.file("north")));
        assert!(
            isle.doc.paths().any(|p| p == real),
            "its folder is followed"
        );
        std::fs::write(&real, NORTH.replace("tower", "rock")).unwrap();
        assert_eq!(isle.doc.outside(&real), Outside::Read);
        assert_eq!(isle.roots()[1], (1, "rock"));
        isle.nudge("rock");
        assert_eq!(isle.save(), ["north"]);
        assert!(isle.file("north").is_symlink());
        assert!(std::fs::read_to_string(&real).unwrap().contains("rock"));
        // Changed with no word of it, it is not written over.
        std::fs::write(&real, NORTH).unwrap();
        isle.nudge("rock");
        assert!(isle.doc.save(Saving::Asked).is_err());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), NORTH);
    }

    /// The scenes of the repository, in one file, are saved as they always were:
    /// with the bytes they have, and an edit changes only its own.
    #[test]
    fn a_scene_in_one_file_is_saved_with_its_bytes() {
        let scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes");
        let dir = tempfile::tempdir().unwrap();
        let mut seen = 0;
        for scene in std::fs::read_dir(scenes).unwrap() {
            let scene = scene.unwrap().path();
            if !scene.to_string_lossy().ends_with(".scene.ron") {
                continue;
            }
            let text = std::fs::read_to_string(&scene).unwrap();
            let mut want = Scene::from_ron(&text).unwrap();
            let file = dir.path().join(scene.file_name().unwrap());
            std::fs::write(&file, &text).unwrap();
            let mut doc = Doc::open(file.clone(), text.clone()).unwrap();
            assert!(!doc.dirty() && doc.unsaved().is_empty());
            doc.save(Saving::Asked).unwrap();
            let now = std::fs::read_to_string(&file).unwrap();
            assert!(now == want.to_ron_over(&text), "{}", scene.display());
            for scene in [&mut *doc.scene, &mut want] {
                scene.entities[0].transform.pos[0] += 1.0;
            }
            assert_eq!(doc.unsaved(), std::slice::from_ref(&file));
            doc.save(Saving::Asked).unwrap();
            let edited = std::fs::read_to_string(&file).unwrap();
            assert!(edited == want.to_ron_over(&now), "{}", scene.display());
            assert!(!doc.dirty());
            seen += 1;
        }
        assert!(seen >= 10, "{seen}");
    }

    /// A scene in one file is held to the same.
    #[test]
    fn a_scene_in_one_file_goes_over_nothing_unseen() {
        let mut isle = Isle::new();
        let mut doc = Doc::open(isle.file("north"), NORTH.into()).unwrap();
        doc.scene.entities[0].name = "mine".into();
        doc.commit(true);
        std::fs::write(isle.file("north"), MARKS).unwrap();
        assert!(doc.save(Saving::Asked).is_err());
        assert!(matches!(doc.outside(&isle.file("north")), Outside::Same));
        assert!(doc.save(Saving::Asked).unwrap_err().contains("broken"));
        assert_eq!(isle.text("north"), MARKS);
        assert!(doc.undo() && doc.dirty(), "the file is another");
        std::fs::remove_file(isle.file("north")).unwrap();
        assert_eq!(doc.outside(&isle.file("north")), Outside::Gone);
        assert_eq!(doc.unsaved(), [isle.file("north")]);
        assert_eq!(doc.save(Saving::Asked).unwrap().len(), 1);
        assert_eq!(isle.text("north"), NORTH, "with the bytes it had");
        assert!(!doc.dirty());
        // Under another name, and back when that could not be written.
        std::mem::swap(&mut isle.doc, &mut doc);
        isle.doc.is_at(isle.dir.path().join("a".repeat(300)));
        assert!(isle.doc.save(Saving::Asked).is_err());
        isle.doc.is_at(isle.file("north"));
        assert!(!isle.doc.dirty());
    }

    #[test]
    fn a_broken_file_with_no_edit_holds_back_no_other() {
        for (broken, edit, edited) in [("north", "boat", "south"), ("isle", "tower", "north")] {
            let mut isle = Isle::new();
            isle.nudge(edit);
            assert!(isle.outside(broken, MARKS).is_err());
            // (What the question on closing lists, and an autosave copies.)
            assert_eq!(isle.unsaved(), [edited]);
            let written = isle.doc.save(Saving::Asked).unwrap();
            assert_eq!(names(written.into_iter().map(|w| w.file)), [edited]);
            assert_eq!(isle.text(broken), MARKS);
            assert!(isle.doc.dirty() && isle.unsaved().is_empty());
            let why = isle.doc.never_saved();
            assert!(why.len() == 1 && why[0].contains(broken), "{why:?}");
        }
    }

    /// The text a save of the document did not finish is nobody's work to
    /// mend: the next one writes it again.
    #[test]
    fn a_half_written_file_is_written_again() {
        let mut isle = Isle::new();
        isle.nudge("tower");
        isle.nudge("boat");
        CUT.set(Some(10));
        let why = isle.doc.save(Saving::Asked).unwrap_err();
        assert!(why.contains("north"), "{why}");
        assert_eq!(isle.text("north").len(), 10);
        assert_eq!(isle.save(), ["north", "south"]);
        assert_eq!(isle.x_on_disk("north", 0), 1.0);
    }

    #[cfg(unix)]
    #[test]
    fn a_save_that_can_not_make_a_folder_says_what_it_saved() {
        let mut isle = Isle::new();
        isle.doc.add_part("deep/cave").unwrap();
        isle.doc.commit(true);
        isle.push("bat", 3);
        isle.nudge("tower");
        std::os::unix::fs::symlink("nowhere/at/all", isle.dir.path().join("deep")).unwrap();
        let why = isle.doc.save(Saving::Asked).unwrap_err();
        assert!(
            why.contains("folder of") && why.contains("cave.scene.ron"),
            "{why}"
        );
        assert!(
            why.contains("saved: north; not saved: deep/cave, isle"),
            "{why}"
        );
        assert_eq!(isle.x_on_disk("north", 0), 1.0);
        assert_eq!(isle.text("isle"), ISLE);
    }

    #[cfg(unix)]
    #[test]
    fn two_new_parts_that_are_one_file_are_not_written_over_each_other() {
        let mut isle = Isle::new();
        for name in ["caves", "grotto"] {
            isle.doc.add_part(name).unwrap();
            isle.doc.commit(true);
        }
        std::os::unix::fs::symlink(isle.file("caves"), isle.file("grotto")).unwrap();
        isle.push("bat", 3);
        isle.push("drop", 4);
        let why = isle.doc.save(Saving::Asked).unwrap_err();
        assert!(why.contains("are one file"), "{why}");
        assert!(!isle.file("caves").exists());
        assert_eq!(isle.text("isle"), ISLE);
        // With no file yet, names that differ in case only are one on some
        // systems.
        let mut isle = Isle::new();
        isle.doc.add_part("caves").unwrap();
        let why = isle.doc.add_part("Caves").unwrap_err();
        assert!(why.contains("one file"), "{why}");
    }

    /// Play reads every file: each is asked about, not only the level's own.
    #[test]
    fn what_reads_the_files_asks_about_every_one() {
        let mut isle = Isle::new();
        let theirs = SOUTH.replace("pier", "dock");
        std::fs::write(isle.file("south"), &theirs).unwrap();
        let why = isle.doc.may_write(Saving::OnTheWay).unwrap_err();
        assert!(why.contains("south"), "{why}");
        assert_eq!(isle.text("south"), theirs);
    }

    #[test]
    fn what_is_held_on_to_goes_under_a_root_of_another_file() {
        let mut isle = Isle::new();
        let pier = isle.at("pier");
        isle.doc.follow(Some(pier.clone()));
        let tower = isle.at("tower");
        isle.doc.scene.reparent(&pier, Some(&tower)).unwrap();
        isle.doc.commit(true);
        assert_eq!(isle.doc.followed(), Some(&*isle.at("pier")));
        // And out again, a root of the level's own file.
        let under = isle.at("pier");
        isle.doc.scene.reparent(&under, None).unwrap();
        isle.doc.commit(true);
        assert_eq!(isle.doc.followed(), Some(&*isle.at("pier")));
    }
}
