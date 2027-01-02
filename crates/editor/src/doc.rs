//! The document being edited — a scene, or a prefab opened for editing
//! (Blender-style "edit the source, every instance follows") — with
//! undo/redo.
//!
//! No edit says what it does: after each UI frame the app calls
//! [`Doc::commit`]; if the scene differs from the last committed one and no
//! pointer button / text field is still active, what differs goes on the undo
//! stack. Drags and typing coalesce into one step automatically, and every
//! edit path (inspector, gizmo, hierarchy, file reload) is covered without
//! per-command bookkeeping. Dirty state compares against the saved scene,
//! so undoing back to it makes the document clean again.
//!
//! The comparisons look only where something was handed out for writing, and
//! a step holds only what differs ([`crate::changes`], issue #329).

use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use trino_scene::clip::Refs;
use trino_scene::{Entity, Prefab, Scene};

use crate::changes::{Difference, Patch, Places, Tracked, carry, diff, new_rev, same_head};
use crate::level_files::{Files, Parts, Written, in_the_order_of, same_parts, same_roots};
use crate::selection::Selection;

const MAX_UNDO: usize = 200;
/// More than a frame ever makes.
const MAX_LOG: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub enum DocKind {
    Scene,
    /// Editing `prefabs/<name>` (its root is `scene.entities[0]`). A variant
    /// is what it changes in its base: the entity is an instance of that, with
    /// nothing else that is its own, and is edited as one is.
    Prefab {
        logical: String,
        variant: bool,
    },
}

/// What a document is saved for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saving {
    /// The person asked for it: Save, Save All, the question when it closes.
    Asked,
    /// It is on the way to what they asked for: Play, back from a prefab.
    OnTheWay,
}

/// A scene the edited one is compared with, and where they may differ.
struct Mark {
    scene: Scene,
    /// Its parts, besides their entities.
    parts: Parts,
    places: Places,
    /// Where the scenes differ, as of the last [`Doc::sync`]: one place of them
    /// all.
    differs: Option<Difference>,
    /// By what the files say: in a level, the order between the roots of two
    /// files is in none of them.
    by_file: bool,
    /// A file has another number of roots here, as last counted: it is not
    /// only their order until the list of roots changes.
    uneven: bool,
}

impl Mark {
    fn new(scene: &Scene, parts: &Parts, by_file: bool) -> Mark {
        Mark {
            scene: scene.clone(),
            parts: parts.clone(),
            places: Places::default(),
            differs: None,
            by_file,
            uneven: false,
        }
    }

    /// Ask again, `now` being the scene, which may differ in `places` too.
    /// `refiled`: a root may be another one, or in another file, than before.
    fn look(&mut self, now: &mut Scene, places: &Places, refiled: bool) {
        self.places.merge(places);
        self.uneven &= !refiled;
        let still = self.differs.as_ref();
        if !still.is_some_and(|d| d.holds(now, &mut self.scene)) {
            self.differs = self.places.difference(now, &mut self.scene);
        }
        // Is it only the order between the roots of two files? With each root
        // where it was, in the file it was, it is not: nothing is gone over
        // to say so.
        if self.by_file
            && !now.parts.is_empty()
            && self.differs.is_some()
            && !self.uneven
            && self.places.refiles(&self.scene, now)
        {
            // This order between files is as good as the one held: from here
            // on, what differs is where it is.
            if in_the_order_of(&mut self.scene, now) {
                self.places.of_roots(&self.scene, now);
                self.differs = self.places.difference(now, &mut self.scene);
            } else {
                self.uneven = true;
            }
        }
    }

    /// Is `now` what it holds, the parts apart?
    fn is(&self, now: &Scene) -> bool {
        let but_order = || same_head(now, &self.scene) && same_roots(now, &self.scene);
        self.scene == *now || self.by_file && but_order()
    }

    /// It becomes `now`, by changing only what differs. What comes back
    /// takes it from there to what it was.
    fn catch_up(&mut self, now: &mut Scene) -> Patch {
        let patch = diff(&mut self.scene, now, &self.places);
        self.places = Places::default();
        self.differs = None;
        self.uneven = false;
        patch.apply(&mut self.scene)
    }
}

/// What a step did besides its scene, to files.
#[derive(Clone, Debug, PartialEq)]
pub enum Beside {
    /// To a prefab's file, which had one text and has another.
    Prefab(PrefabBeside),
    /// A brush stroke's paint files (issue #372).
    Paint(Vec<PaintBeside>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrefabBeside {
    pub logical: String,
    pub file: PathBuf,
    /// The text it had and has; `None`: there was no file.
    pub was: Option<String>,
    pub now: Option<String>,
    /// What the library had of it before the step: for a `was` that does not
    /// open, which is put back as text all the same.
    pub known: Option<Box<Prefab>>,
}

/// A paint file (`.tpnt` or `.plants.ron`): its path from the project, and
/// what it held and holds (`None`: there was no file).
#[derive(Clone, Debug, PartialEq)]
pub struct PaintBeside {
    pub path: String,
    pub was: Option<Vec<u8>>,
    pub now: Option<Vec<u8>>,
}

impl Beside {
    fn back(self) -> Beside {
        match self {
            Beside::Prefab(p) => {
                let (was, now) = (p.now, p.was);
                Beside::Prefab(PrefabBeside { was, now, ..p })
            }
            Beside::Paint(files) => Beside::Paint(
                files
                    .into_iter()
                    .map(|f| {
                        let (was, now) = (f.now, f.was);
                        PaintBeside { was, now, ..f }
                    })
                    .collect(),
            ),
        }
    }
}

/// An undo or redo step: what takes the scene there, the selection it had
/// there, the parts of the level as they were, and what it did besides (from
/// `now`, it goes to `was`).
type Step = (Patch, Option<Vec<usize>>, Parts, Option<Beside>);

pub struct Doc {
    pub kind: DocKind,
    pub path: PathBuf,
    pub scene: Tracked,
    pub sel: Selection,
    /// Brush strokes whose paint file couldn't be written (issue #372): every
    /// save tries them again, and the document is unsaved until one does.
    pub unwritten: Vec<crate::tools::brush::PaintedFile>,
    /// The edit in progress moves things by as much ([`Doc::begin_move`]).
    moving: bool,
    /// An entity somebody holds on to while the scene is edited
    /// ([`Doc::follow`]).
    followed: Option<Vec<usize>>,
    id: u64,
    /// The scene at the last sync: what `rev` numbers.
    seen: Scene,
    rev: u64,
    /// The last of them that is not of a move alone.
    tree_rev: u64,
    /// The last revisions, and where the one after each differs from it.
    log: VecDeque<(u64, Places)>,
    /// How many entities `seen` has.
    entities: usize,
    committed: Mark,
    /// What its files have, all of them, as far as it is known: an edit
    /// changes nothing of it, a change outside does.
    saved: Mark,
    /// The active entity of the committed scene: the last one before the edit
    /// in flight, by its path before it.
    before: Option<Vec<usize>>,
    /// How many times an edit has ended, an undo or a redo too.
    pub edits: u64,
    /// The text of its own file when it was last read here, or written.
    pub disk_text: Arc<str>,
    /// The parts of a level in several files, and what else the files have
    /// ([`crate::level_files`]).
    pub files: Files,
    /// Another number whenever what is known of the files changes.
    disk_rev: u64,
    /// What a person has to be told of the files, not said yet.
    pub news: Vec<String>,
    /// What a save that ended in the middle did write, for whoever asked.
    pub half: Vec<Written>,
    /// The names of the parts put away: neither drawn nor listed.
    pub away: BTreeSet<String>,
    /// The part new roots go in, by name; empty for the document's own file.
    pub active: String,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// What the next step does besides the scene, and what the last one that
    /// was undone or redone asks for.
    beside: Option<Beside>,
    asked: Option<Beside>,
}

/// How many entities `list` holds, all the way down.
pub fn count(list: &[Entity]) -> usize {
    let of = |e: &Entity| {
        trino_scene::tally::visit();
        1 + count(&e.children)
    };
    list.iter().map(of).sum()
}

impl Doc {
    pub fn scene(path: PathBuf, scene: Scene, disk_text: String) -> Self {
        Doc::with(path, scene, disk_text, Files::default())
    }

    /// The same with the `files` of its parts.
    pub(crate) fn with(path: PathBuf, scene: Scene, disk_text: String, files: Files) -> Self {
        Doc {
            kind: DocKind::Scene,
            path,
            followed: None,
            id: new_rev(),
            seen: scene.clone(),
            rev: new_rev(),
            tree_rev: new_rev(),
            log: VecDeque::new(),
            entities: count(&scene.entities),
            committed: Mark::new(&scene, files.shown(), false),
            saved: Mark::new(&scene, files.shown(), true),
            scene: Tracked::new(scene),
            sel: Selection::default(),
            unwritten: Vec::new(),
            moving: false,
            before: None,
            edits: 0,
            disk_text: disk_text.into(),
            files,
            disk_rev: new_rev(),
            news: Vec::new(),
            half: Vec::new(),
            away: BTreeSet::new(),
            active: String::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            beside: None,
            asked: None,
        }
    }

    /// The document's own number, whatever its content.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The number of the scene's content as of the last [`sync`](Self::sync):
    /// another one after any change, of any document. What is made from the
    /// scene keeps it to know when to be made again.
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// [`rev`](Self::rev), but the same while entities only move: what is made
    /// from the tree, and from no position, is kept by it through a drag.
    pub fn tree_rev(&self) -> u64 {
        self.tree_rev
    }

    /// Where the scene may differ from what it was at `rev`; `None` for a
    /// revision too old, or of another document.
    pub fn since(&self, rev: u64) -> Option<Places> {
        let mut places = Places::default();
        if rev == self.rev {
            return Some(places);
        }
        let from = self.log.iter().position(|(r, _)| *r == rev)?;
        for (_, p) in self.log.iter().skip(from) {
            places.merge(p);
        }
        Some(places)
    }

    /// How many entities the scene has, as of the last sync.
    pub fn entities(&self) -> usize {
        self.entities
    }

    /// Take in what was edited since the last call: once a frame before the
    /// scene is resolved, and before a question is asked right after edits.
    pub fn sync(&mut self) {
        if self.scene.touched().is_empty() || self.scene.is_open() {
            return;
        }
        let (places, now) = self.scene.take_touched();
        let patch = diff(&mut self.seen, now, &places);
        if patch.is_empty() {
            return;
        }
        let (places, moves) = (patch.places(), patch.only_moves());
        let refiled = places.refiles(&self.seen, now);
        if let Some(path) = &self.followed {
            self.followed = carry(&patch, &mut self.seen, now, path);
        }
        let _ = patch.apply(&mut self.seen);
        if self.log.len() == MAX_LOG {
            self.log.pop_front();
        }
        self.log.push_back((self.rev, places.clone()));
        self.rev = new_rev();
        if !moves {
            self.tree_rev = self.rev;
            self.entities = count(&self.seen.entities);
        }
        for mark in [&mut self.committed, &mut self.saved] {
            mark.look(now, &places, refiled);
        }
        #[cfg(test)]
        self.check();
    }

    /// The scene is the same and what is shown of it is not: a new revision.
    pub(crate) fn seen_otherwise(&mut self) {
        if self.log.len() == MAX_LOG {
            self.log.pop_front();
        }
        self.log.push_back((self.rev, Places::everywhere()));
        self.rev = new_rev();
    }

    /// Hold on to the entity at `path`: [`followed`](Self::followed) is where
    /// it is after any edit, undo, redo and reload.
    pub fn follow(&mut self, path: Option<Vec<usize>>) {
        self.sync();
        self.followed = path;
    }

    /// Where the entity of [`follow`](Self::follow) is, as of the last sync:
    /// `None` once it was deleted, or could be more than one.
    pub fn followed(&self) -> Option<&[usize]> {
        self.followed.as_deref()
    }

    /// Every test that edits a document asks whether what was noted is what
    /// a comparison of everything says.
    #[cfg(test)]
    fn check(&self) {
        if self.entities <= crate::kept::CHECKED {
            assert!(self.seen == self.scene, "an edit was not seen");
            assert_eq!(self.entities, count(&self.scene.entities));
            for mark in [&self.committed, &self.saved] {
                assert_eq!(mark.differs.is_some(), !mark.is(&self.scene));
            }
        }
    }

    /// What its files have.
    pub(crate) fn saved(&self) -> (&Scene, &Parts) {
        (&self.saved.scene, &self.saved.parts)
    }

    /// `scene` and `parts` are what its files have, whatever is here.
    pub(crate) fn compare_with(&mut self, scene: &Scene, parts: &Parts) {
        self.sync();
        self.saved = Mark::new(scene, parts, true);
        let (_, now) = self.scene.take_touched();
        self.saved.look(now, &Places::everywhere(), true);
        self.files_moved();
    }

    /// Its files have what is here.
    pub(crate) fn saved_as_it_is(&mut self) {
        self.sync();
        let _ = self.saved.catch_up(self.scene.take_touched().1);
        self.saved.parts = self.files.shown().clone();
        self.files_moved();
    }

    /// Something else is known of its files.
    pub(crate) fn files_moved(&mut self) {
        self.disk_rev = new_rev();
    }

    /// What [`Doc::unsaved`] depends on, as numbers.
    pub fn unsaved_of(&self) -> [u64; 3] {
        [self.id, self.rev, self.disk_rev]
    }

    /// Does the scene differ from `mark`, edits not synced yet included?
    fn differs(&self, mark: &Mark) -> bool {
        let scenes = match self.scene.touched().is_empty() {
            true => mark.differs.is_some(),
            false => !mark.is(&self.scene),
        };
        scenes || !same_parts(self.files.shown(), &mark.parts)
    }

    /// Does the document differ from what its files have, as far as that can
    /// be compared?
    pub(crate) fn differs_from_saved(&self) -> bool {
        self.differs(&self.saved)
    }

    /// Open a prefab for editing as a one-root scene.
    pub fn prefab(logical: String, path: PathBuf, prefab: &Prefab, disk_text: String) -> Self {
        let variant = prefab.base.is_some();
        let mut doc = Doc::scene(path, scene_of(&logical, prefab), disk_text);
        doc.kind = DocKind::Prefab { logical, variant };
        doc.select_only(Some(doc.root()));
        doc.before = doc.sel.active().cloned();
        doc
    }

    /// Every selected path, primary first.
    pub fn selection(&self) -> Vec<Vec<usize>> {
        self.sel.iter().cloned().collect()
    }

    /// Plain click: select only `path` (or nothing).
    pub fn select_only(&mut self, path: Option<Vec<usize>>) {
        self.sel.set(path, Vec::new());
    }

    /// Ctrl/Shift+click: add `path` (becoming the active one) or remove it.
    pub fn toggle(&mut self, path: Vec<usize>) {
        self.sel.toggle(path);
    }

    /// Box select / select all: the first path becomes the active one.
    pub fn select_many(&mut self, paths: Vec<Vec<usize>>) {
        self.sel.set(None, paths);
    }

    /// The entity at `path` as it was before the edit in progress, or as it
    /// is without one.
    pub fn before_edit(&self, path: &[usize]) -> Option<&Entity> {
        // (A path of the scene with instances open is none of the committed one.)
        let committed = &self.committed.scene;
        committed.get(path).filter(|_| !self.scene.is_open())
    }

    /// An edit that moves things by as much, from where they were, has begun:
    /// what was edited until now is a step of its own, so where they were is
    /// what [`before_edit`](Self::before_edit) says. The edit has changed the
    /// entity at `path` already, which was `was` (its children apart).
    pub fn begin_move(&mut self, path: &[usize], was: &Entity) {
        if self.moving || self.scene.is_open() {
            return;
        }
        let put = |scene: &mut Tracked, e: Entity| {
            let mut at = scene.own(path)?;
            Some(std::mem::replace(&mut *at, e))
        };
        if let Some(now) = put(&mut self.scene, was.clone()) {
            self.commit(true);
            put(&mut self.scene, now);
        }
        self.moving = true;
    }

    /// The edit in progress is another one.
    pub fn end_move(&mut self) {
        self.moving = false;
    }

    /// Take back what was edited since the last [`sync`](Self::sync), which
    /// may differ in `places` too.
    pub(crate) fn take_back(&mut self, places: &Places) {
        let (mut all, now) = self.scene.take_touched();
        all.merge(places);
        let _ = diff(now, &mut self.seen, &all).apply(now);
        #[cfg(test)]
        assert!(self.seen == self.scene, "an edit was not taken back");
    }

    /// Drop selections that no longer point at an entity that is shown, or at
    /// a part of an instance ([`crate::parts`], which knows whether it has it).
    pub(crate) fn prune_selection(&mut self) {
        let away = self.away();
        let scene = &self.scene;
        let root = |p: &[usize]| p.first().and_then(|r| scene.entities.get(*r));
        let there = |p: &[usize]| match crate::parts::split(p) {
            Some((instance, _)) => scene.get(instance).is_some_and(|e| e.prefab.is_some()),
            None => scene.get(p).is_some(),
        };
        self.sel
            .retain(|p| there(p) && !root(p).is_some_and(|root| away.contains(&root.part)));
    }

    pub fn is_prefab(&self) -> bool {
        matches!(self.kind, DocKind::Prefab { .. })
    }

    pub fn is_variant(&self) -> bool {
        matches!(self.kind, DocKind::Prefab { variant: true, .. })
    }

    /// Where a prefab's root is: the entity, or the parts' own of a variant.
    pub fn root(&self) -> Vec<usize> {
        match (self.is_variant(), self.scene.is_open()) {
            (false, _) => vec![0],
            (true, false) => vec![0, crate::parts::PARTS],
            (true, true) => vec![0, 0],
        }
    }

    /// Is `path` a prefab's root? (The one thing it can not be without.)
    pub fn is_root(&self, path: &[usize]) -> bool {
        self.is_prefab() && (path == [0] || path == self.root())
    }

    /// The prefab a document is, as its file has it.
    pub fn prefab_in(&self) -> Option<Prefab> {
        let DocKind::Prefab { variant, .. } = self.kind else {
            return None;
        };
        Some(prefab_of(variant, &self.scene))
    }

    /// How references in it name its entities. (A variant's are an
    /// instance's.)
    pub fn refs(&self) -> Refs {
        match self.kind {
            DocKind::Prefab { variant: false, .. } => Refs::Prefab,
            _ => Refs::Scene,
        }
    }

    pub fn title(&self) -> String {
        match &self.kind {
            DocKind::Scene => self.scene.name.clone(),
            DocKind::Prefab { logical, .. } => logical.clone(),
        }
    }

    /// Is anything here not what the files have? No with nothing to lose, yes
    /// while a file lacks an edit, is gone, or has a text that is not shown.
    pub fn dirty(&self) -> bool {
        !self.unwritten.is_empty() || self.differs(&self.saved) || self.own_is_lost()
    }

    /// The text a save writes in the document's own file. What didn't change
    /// since the file was read keeps its lines: its comments and layout too.
    #[cfg(test)]
    pub fn to_text(&self) -> String {
        text_of(&self.kind, &self.scene, &self.disk_text)
    }

    /// Edits kept from a session that died, over the file as it is: an
    /// undoable step, and unsaved. (Whoever asked for them was told that they
    /// replace what the file has.)
    pub fn recover(&mut self, scene: Scene) {
        let parts = self.files.shown().clone();
        self.step_to(scene, parts);
        self.goes_over_own();
    }

    /// Replace the content by what the document's own file has now, `text`, as
    /// an undoable step.
    pub fn reload_from(&mut self, scene: Scene, text: String) {
        let parts = self.files.shown().clone();
        self.put(scene, parts);
        self.own_read(text.into());
        self.saved_as_it_is();
    }

    /// The document becomes `scene` with `parts`: an undoable step, the edit in
    /// flight one before it.
    pub(crate) fn step_to(&mut self, scene: Scene, parts: Parts) {
        self.commit(true);
        self.put(scene, parts);
    }

    /// The same, the edit in flight going in the same step.
    fn put(&mut self, scene: Scene, parts: Parts) {
        // (An edit is of every entity selected: one that has the place of
        // another now is not one of them.)
        let name_of = |s: &Scene, p: &[usize]| s.get(p).map(|e| e.name.clone());
        let others = self.sel.others().iter();
        let others: Vec<_> = others
            .map(|p| (p.clone(), name_of(&self.scene, p)))
            .collect();
        *self.scene = scene;
        self.show(parts);
        self.sync();
        self.push_undo();
        let now = &self.scene;
        let same = |(p, name): &(Vec<usize>, _)| *name == name_of(now, p);
        let others = others.into_iter().filter(same).map(|(p, _)| p).collect();
        self.sel.set(self.sel.active().cloned(), others);
        self.prune_selection();
    }

    /// The parts are `parts` from now on.
    fn show(&mut self, parts: Parts) {
        // (What a part's file asks for is of the content, and in no entity.)
        if !same_parts(self.files.shown(), &parts) {
            self.seen_otherwise();
        }
        self.files.show(parts);
    }

    /// The scene as it is becomes the committed one, the way back a step.
    fn push_undo(&mut self) {
        self.edits += 1;
        let back = self.committed.catch_up(self.scene.take_touched().1);
        let beside = self.beside.take();
        let before = std::mem::replace(&mut self.before, self.sel.active().cloned());
        let parts = std::mem::replace(&mut self.committed.parts, self.files.shown().clone());
        self.undo.push((back, before, parts, beside));
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Record an undo step if the scene changed and the user is done
    /// interacting (`settled`). Returns true when a step was recorded.
    pub fn commit(&mut self, settled: bool) -> bool {
        // (With instances open the scene is no version of the document.)
        if self.scene.is_open() {
            return false;
        }
        self.sync();
        self.moving &= !settled;
        if !self.differs(&self.committed) {
            self.before = self.sel.active().cloned();
            return false;
        }
        if !settled {
            return false;
        }
        self.push_undo();
        self.let_go();
        true
    }

    /// The edits that are not a step yet, one at least, did this besides: they
    /// are one now.
    pub fn commit_with(&mut self, beside: Beside) {
        self.beside = Some(beside);
        if !self.commit(true) {
            self.beside = None;
        }
    }

    /// A step of `beside` alone, or with the edits not committed yet: a
    /// stroke on an entity the scene names already changes no line of it.
    pub fn commit_beside(&mut self, beside: Beside) {
        self.beside = Some(beside);
        if !self.commit(true) {
            self.push_undo();
            self.let_go();
        }
    }

    /// The step just recorded did this besides: what its undo turns back.
    pub fn amend_beside(&mut self, beside: Beside) {
        if let Some(step) = self.undo.last_mut() {
            step.3 = Some(beside);
        }
    }

    /// What the last undo or redo is to do besides the scene, asked once.
    pub fn take_asked(&mut self) -> Option<Beside> {
        self.asked.take()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.differs(&self.committed)
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        // Uncommitted in-flight change: commit it first so it can be redone.
        self.commit(true);
        let Some(step) = self.undo.pop() else {
            return false;
        };
        let back = self.go(step);
        self.redo.push(back);
        self.let_go();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        // An edit still in flight: the step leads from the committed scene,
        // and its undo comes back to the edit.
        self.sync();
        let (_, now) = self.scene.take_touched();
        let edit = diff(now, &mut self.committed.scene, &self.committed.places);
        if !edit.is_empty()
            && let Some((below, ..)) = self.undo.last_mut()
        {
            // The step under it leads from the committed scene as well, and
            // will be taken from the edit.
            *below = edit.clone().then(std::mem::take(below));
        }
        let edit = self.scene.apply(edit);
        let (back, selected, parts, beside) = self.go(step);
        self.undo.push((back.then(edit), selected, parts, beside));
        self.let_go();
        true
    }

    /// Take the scene, all of it committed, where `step` leads. What comes
    /// back leads here.
    fn go(&mut self, (patch, selected, parts, beside): Step) -> Step {
        self.edits += 1;
        let listed = self.scene.parts.clone();
        let here = self.files.shown().clone();
        self.asked = beside.clone();
        let beside = beside.map(Beside::back);
        let selected_here = self.sel.active().cloned();
        let back = (self.scene.apply(patch), selected_here, here, beside);
        self.show(parts);
        self.sync();
        self.listed_again(&listed);
        let _ = self.committed.catch_up(self.scene.take_touched().1);
        self.committed.parts = self.files.shown().clone();
        self.select_only(selected);
        self.prune_selection();
        self.before = self.sel.active().cloned();
        back
    }
}

/// `there`, the file of `logical`, is what is about to be written over it, a
/// `variant` or a whole prefab. One that became the other since says other
/// things, and they would be gone.
pub fn same_sort(logical: &str, variant: bool, there: &Prefab) -> Result<(), String> {
    match (&there.base, variant) {
        (Some(base), false) => Err(format!(
            "`{logical}` is a variant of `{}` in its file now, and a whole prefab here",
            base.path
        )),
        (None, true) => Err(format!(
            "`{logical}` is a whole prefab in its file now, and a variant here"
        )),
        _ => Ok(()),
    }
}

/// The scene a prefab is edited as.
pub fn scene_of(logical: &str, prefab: &Prefab) -> Scene {
    let mut scene = Scene::new(logical);
    let name = logical.rsplit('/').next().unwrap_or(logical);
    scene.entities.push(prefab.as_written(name).into_owned());
    scene
}

/// The prefab a scene is that one is edited as.
fn prefab_of(variant: bool, scene: &Scene) -> Prefab {
    let root = scene.entities.first();
    match root.and_then(|e| e.prefab.as_ref()).filter(|_| variant) {
        Some(base) => Prefab::variant(base.clone()),
        None => Prefab::new(root.cloned().unwrap_or_else(|| Entity::new("root"))),
    }
}

/// The text of a document over the one its file has ([`Doc::to_text`]).
pub fn text_of(kind: &DocKind, scene: &Scene, disk_text: &str) -> String {
    match kind {
        DocKind::Scene => scene.to_ron_over(disk_text),
        DocKind::Prefab { variant, .. } => prefab_of(*variant, scene).to_ron_over(disk_text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level_files::Outside;

    fn doc() -> Doc {
        let mut s = Scene::new("t");
        s.entities.push(Entity::new("a"));
        Doc::scene(PathBuf::from("x.scene.ron"), s, String::new())
    }

    #[test]
    fn edits_coalesce_until_settled_and_undo_restores() {
        let mut d = doc();
        d.scene.entities[0].transform.pos[0] = 1.0;
        assert!(!d.commit(false), "still dragging");
        d.scene.entities[0].transform.pos[0] = 2.0;
        assert!(d.commit(true));
        assert!(d.dirty());
        assert!(d.undo());
        assert_eq!(d.scene.entities[0].transform.pos[0], 0.0);
        assert!(!d.dirty(), "back at the saved state");
        assert!(d.redo());
        assert_eq!(d.scene.entities[0].transform.pos[0], 2.0);
    }

    /// An undo selects what was selected before the edit, by where it was then,
    /// and a redo what was after it.
    #[test]
    fn a_step_back_selects_what_was_selected_there() {
        let mut d = doc();
        d.scene.entities.push(Entity::new("b"));
        assert!(d.commit(true));
        d.select_only(Some(vec![0]));
        assert!(!d.commit(true), "a frame with no edit");
        // Put last: another one is where it was.
        d.scene.entities.swap(0, 1);
        d.select_only(Some(vec![1]));
        assert!(!d.commit(false), "still held");
        assert!(d.commit(true));
        assert!(d.undo());
        assert_eq!(d.scene.entities[0].name, "a");
        assert_eq!(d.sel.active(), Some(vec![0]).as_ref());
        assert!(d.redo());
        assert_eq!(d.sel.active(), Some(vec![1]).as_ref());
        // Selected after an edit, it is of the next one alone.
        d.select_only(Some(vec![0]));
        d.commit(true);
        d.scene.entities[0].visible = false;
        assert!(d.undo(), "in flight still");
        assert_eq!(d.sel.active(), Some(vec![0]).as_ref());
        assert!(d.undo());
        assert_eq!(
            d.sel.active(),
            Some(vec![0]).as_ref(),
            "`a`, as before it moved"
        );
        assert_eq!(d.scene.entities[0].name, "a");
    }

    #[test]
    fn undo_includes_an_uncommitted_change() {
        let mut d = doc();
        d.scene.entities.push(Entity::new("b"));
        assert!(d.undo());
        assert_eq!(d.scene.entities.len(), 1);
        assert!(d.redo());
        assert_eq!(d.scene.entities.len(), 2);
    }

    /// The count of the entities, which says what a scene is too large for,
    /// follows whatever adds or takes one; the tree's revision too, and it
    /// stays while entities only move.
    #[test]
    fn the_count_of_the_entities_follows_every_edit() {
        let mut d = doc();
        let mut last = d.tree_rev();
        let mut at = |d: &mut Doc, n: usize| {
            d.sync();
            assert_eq!(d.entities(), n);
            assert_ne!(d.tree_rev(), std::mem::replace(&mut last, d.tree_rev()));
        };
        assert_eq!(d.entities(), 1);
        d.scene.entities.push(Entity::new("b"));
        at(&mut d, 2);
        let two = vec![Entity::new("c"), Entity::new("d")];
        d.scene.get_mut(&[1]).unwrap().children = two;
        at(&mut d, 4);
        assert!(d.commit(true) && d.undo());
        at(&mut d, 1);
        assert!(d.redo());
        at(&mut d, 4);
        d.scene.get_mut(&[1]).unwrap().children.pop();
        at(&mut d, 3);
        let mut other = Scene::new("t");
        other.entities = (0..5).map(|i| Entity::new(format!("e{i}"))).collect();
        d.reload_from(other, String::new());
        assert_eq!(d.entities(), 5);

        let (rev, tree) = (d.rev(), d.tree_rev());
        d.scene.own(&[3]).unwrap().transform.pos[0] = 1.0;
        d.sync();
        assert!(d.rev() != rev && d.tree_rev() == tree, "a move");
        d.scene.own(&[3]).unwrap().name = "other".into();
        d.sync();
        assert_ne!(d.tree_rev(), tree, "a name");
    }

    #[test]
    fn redo_over_an_uncommitted_change_can_come_back_to_it() {
        let mut d = doc();
        d.scene.entities.push(Entity::new("b"));
        assert!(d.undo());
        d.scene.entities[0].name = "in flight".into();
        assert!(d.redo());
        assert_eq!(
            (d.scene.entities.len(), &*d.scene.entities[0].name),
            (2, "a")
        );
        assert!(d.undo());
        assert_eq!(
            (d.scene.entities.len(), &*d.scene.entities[0].name),
            (1, "in flight")
        );
    }

    /// The step under the redone one is taken from the edit, not from the
    /// committed scene it was made for.
    #[test]
    fn undo_goes_on_past_an_uncommitted_change() {
        let mut d = doc();
        d.scene.entities.push(Entity::new("b"));
        d.commit(true);
        d.scene.entities.push(Entity::new("c"));
        assert!(d.undo());
        d.scene.entities.insert(0, Entity::new("in flight"));
        assert!(d.redo() && d.undo());
        assert_eq!(d.scene.entities[0].name, "in flight");
        assert!(d.undo());
        assert_eq!(*d.scene, *doc().scene);
        assert!(d.redo() && d.redo());
        assert_eq!(d.scene.entities[2].name, "c");
    }

    /// What was handed out and not changed is no edit; a question asked
    /// before the sync counts the edits.
    #[test]
    fn what_is_followed_goes_where_edits_take_it() {
        let mut d = doc();
        d.scene.entities = ["a", "b", "eye"].map(Entity::new).into();
        d.commit(true);
        d.follow(Some(vec![2]));
        d.scene.entities.remove(0);
        d.commit(true);
        assert_eq!(d.followed(), Some(&[1][..]));
        assert!(d.undo());
        assert_eq!(d.followed(), Some(&[2][..]));
        assert!(d.redo());
        assert_eq!(d.followed(), Some(&[1][..]));
        d.scene.get_mut(&[1]).unwrap().name = "other".into();
        d.commit(true);
        assert_eq!(d.followed(), Some(&[1][..]));
        // Another program saves the file.
        let mut scene = d.scene.clone();
        scene.entities.insert(0, Entity::new("new"));
        d.reload_from(scene, String::new());
        assert_eq!(d.followed(), Some(&[2][..]));
        d.scene.entities.remove(2);
        d.sync();
        assert_eq!(d.followed(), None);
        assert!(d.undo());
        assert_eq!(d.followed(), None, "let go is let go");
    }

    #[test]
    fn a_revision_is_a_content() {
        let mut d = doc();
        let first = d.rev();
        let _ = d.scene.get_mut(&[0]);
        d.scene.environment_mut();
        d.sync();
        assert_eq!(d.rev(), first);
        assert!(!d.dirty() && !d.can_undo());
        d.scene.get_mut(&[0]).unwrap().visible = false;
        assert!(d.dirty() && d.can_undo(), "before the sync");
        assert_eq!(d.rev(), first);
        assert!(!d.commit(false));
        assert_ne!(d.rev(), first);
        assert!(d.dirty() && d.can_undo());
        // Back by hand: nothing to save, nothing to undo.
        d.scene.get_mut(&[0]).unwrap().visible = true;
        d.sync();
        assert!(!d.dirty() && !d.can_undo());
        assert_ne!(doc().rev(), doc().rev(), "no two documents share one");
    }

    #[test]
    fn multi_selection_toggles_and_prunes() {
        let mut d = doc();
        d.scene.entities.push(Entity::new("b"));
        d.scene.entities.push(Entity::new("c"));
        d.commit(true);
        d.select_only(Some(vec![0]));
        d.toggle(vec![1]);
        assert_eq!(d.sel.active(), Some(&vec![1]), "last clicked is active");
        assert_eq!(d.selection(), vec![vec![1], vec![0]]);
        d.toggle(vec![1]);
        assert_eq!(d.selection(), vec![vec![0]]);
        d.select_many(vec![vec![2], vec![0]]);
        let sel = d.selection();
        assert!(sel.contains(&vec![0]) && sel.contains(&vec![2]) && !sel.contains(&vec![1]));
        // (A frame goes by between the selection and an edit.)
        assert!(!d.commit(true));
        d.scene.entities.truncate(1);
        d.commit(true);
        assert!(d.undo());
        assert_eq!(d.sel.active(), Some(&vec![2]), "the edit was of that one");
        assert!(
            d.sel.others().is_empty(),
            "undo resets to the primary selection"
        );
    }

    #[test]
    fn save_reload_and_history_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let mut d = doc();
        d.path = dir.path().join("nested/x.scene.ron");
        assert_eq!(d.title(), "t");
        assert!(!d.can_undo() && !d.can_redo());
        assert!(!d.undo() && !d.redo(), "nothing to undo or redo yet");

        d.scene.entities[0].name = "renamed".into();
        assert!(d.can_undo(), "an uncommitted edit is undoable");
        d.commit(true);
        assert!(d.dirty());
        d.save(Saving::Asked).unwrap();
        assert!(!d.dirty(), "saving makes the document clean");
        let on_disk = std::fs::read_to_string(&d.path).unwrap();
        assert_eq!(*on_disk, *d.disk_text);
        assert_eq!(Scene::from_ron(&on_disk).unwrap(), d.scene);

        // An external edit replaces the scene, prunes a stale selection and
        // stays undoable.
        d.select_many(vec![vec![0], vec![5]]);
        let mut external = d.scene.clone();
        external.entities.clear();
        d.reload_from(external.clone(), external.to_ron());
        assert_eq!(d.sel.active(), None);
        assert!(d.sel.others().is_empty());
        assert!(!d.dirty(), "the reloaded text is the saved state");
        assert!(d.undo());
        assert_eq!(d.scene.entities[0].name, "renamed");

        // Another entity in the place of one selected is not one of them.
        let mut now = d.scene.clone();
        now.entities = ["renamed", "b", "c"].map(Entity::new).to_vec();
        d.reload_from(now.clone(), now.to_ron());
        d.select_many(vec![vec![0], vec![1], vec![2]]);
        now.entities[1].name = "x".into();
        d.reload_from(now.clone(), now.to_ron());
        assert_eq!(d.selection(), [vec![0], vec![2]]);
        assert!(d.undo() && d.undo());

        // The undo stack is capped.
        for i in 0..(MAX_UNDO + 20) {
            d.scene.entities[0].transform.pos[1] = i as f32 + 1.0;
            d.commit(true);
        }
        let mut steps = 0;
        while d.undo() {
            steps += 1;
        }
        assert_eq!(steps, MAX_UNDO);

        // Saving into a path that cannot be a directory fails cleanly.
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        d.path = blocker.join("x.scene.ron");
        assert!(d.save(Saving::Asked).is_err());
    }

    /// What each save does to another program's text, by what the person knows
    /// of it.
    #[test]
    fn a_save_asks_before_it_replaces_what_was_refused() {
        use Saving::{Asked, OnTheWay};
        let dir = tempfile::tempdir().unwrap();
        let mut d = doc();
        d.path = dir.path().join("x.scene.ron");
        d.save(OnTheWay).unwrap();
        let edit = |d: &mut Doc| {
            d.scene.entities[0].transform.pos[1] += 1.0;
            d.commit(true);
        };
        let theirs = Scene::new("theirs").to_ron();
        let write = |d: &Doc, text: &str| {
            std::fs::write(&d.path, text).unwrap();
        };
        let there = |d: &Doc| std::fs::read_to_string(&d.path).unwrap();
        let tell = |d: &mut Doc| {
            let path = d.path.clone();
            d.outside(&path)
        };

        // Told of it over the edits that are there: a save that was asked for
        // keeps those, one on the way to something else does not.
        edit(&mut d);
        write(&d, &theirs);
        assert!(matches!(tell(&mut d), Outside::Left(_)));
        assert!(!d.takes_now(&d.path));
        for _ in 0..2 {
            assert!(d.save(OnTheWay).unwrap_err().contains("File › Save"));
        }
        assert_eq!(there(&d), theirs);
        d.save(Asked).unwrap();
        assert_ne!(there(&d), theirs);
        d.save(OnTheWay).unwrap();

        // Those gone, the document is unsaved and says so once, and the first
        // save after is refused, with other edits and with none.
        for edits in [true, false] {
            edit(&mut d);
            write(&d, &theirs);
            tell(&mut d);
            assert!(d.undo());
            assert_eq!(std::mem::take(&mut d.news).len(), 1);
            assert!(d.dirty() && d.takes_now(&d.path));
            assert!(d.redo() && d.undo() && d.news.is_empty());
            if edits {
                edit(&mut d);
            }
            let why = d.save(Asked).unwrap_err();
            assert!(why.contains("Save again"), "{why}");
            assert_eq!(there(&d), theirs);
            if edits {
                // It was said of these edits. Gone too, it is said again.
                assert!(d.undo());
                assert_eq!(std::mem::take(&mut d.news).len(), 1);
                edit(&mut d);
                assert!(d.save(Asked).is_err());
            }
            assert!(d.save(OnTheWay).is_err());
            assert_eq!(there(&d), theirs);
            d.save(Asked).unwrap();
            assert!(!d.dirty() && !d.takes_now(&d.path));
        }

        // One that can not be read is never written over, however often.
        edit(&mut d);
        write(&d, "<<<<<<< ours");
        for by in [Asked, Asked, OnTheWay] {
            let why = d.save(by).unwrap_err();
            assert!(why.contains("until it is corrected"), "{why}");
            assert!(!why.contains("File › Revert"), "{why}");
        }
        assert_eq!(there(&d), "<<<<<<< ours");

        // A folder in its place is a write that fails.
        std::fs::remove_file(&d.path).unwrap();
        std::fs::create_dir(&d.path).unwrap();
        let why = d.save(Asked).unwrap_err();
        assert!(why.contains("cannot write"), "{why}");
        std::fs::remove_dir(&d.path).unwrap();
        d.save(OnTheWay).unwrap();
    }

    /// The prefab `lamp` open from a file of its own, `x` the height there.
    fn lamp(dir: &std::path::Path) -> (Doc, impl Fn(f32) -> String) {
        let text = |x| Prefab::new(Entity::new("lamp").at([0.0, x, 0.0])).to_ron();
        let path = dir.join("lamp.prefab.ron");
        std::fs::write(&path, text(0.0)).unwrap();
        let prefab = Prefab::from_ron(&text(0.0)).unwrap();
        let doc = Doc::prefab("prefabs/lamp".into(), path, &prefab, text(0.0));
        (doc, text)
    }

    fn raise(d: &mut Doc) {
        d.scene.entities[0].transform.pos[1] += 1.0;
        d.commit(true);
    }

    /// A prefab whose file is a variant by now is a good file: what is said of
    /// it is that, and how to leave it.
    #[test]
    fn a_prefab_that_became_a_variant_is_not_called_broken() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _) = lamp(dir.path());
        let base = trino_scene::PrefabInstance::new("prefabs/other");
        let variant = Prefab::variant(base).to_ron();
        raise(&mut d);
        std::fs::write(&d.path, &variant).unwrap();
        let why = d.save(Saving::Asked).unwrap_err();
        assert!(why.contains("is a variant of `prefabs/other`"), "{why}");
        assert!(why.contains("Undo the edits here"), "{why}");
        assert!(!why.contains("broken") && !why.contains("delete"), "{why}");
        assert!(d.undo());
        assert!(d.save(Saving::Asked).unwrap().is_empty());
        let never = d.never_saved().join("; ");
        assert!(never.contains("is left as it is"), "{never}");
        assert!(
            !never.contains("broken") && !never.contains("delete"),
            "{never}"
        );
        assert_eq!(std::fs::read_to_string(&d.path).unwrap(), variant);
    }

    /// Recover replaces what the file has, as its question says: the save
    /// after it does not ask again.
    #[test]
    fn a_recovered_prefab_goes_over_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, text) = lamp(dir.path());
        std::fs::write(&d.path, text(5.0)).unwrap();
        let mut kept = d.scene.clone();
        kept.entities[0].transform.pos[1] = 2.0;
        d.recover(kept);
        d.save(Saving::Asked).unwrap();
        assert_eq!(std::fs::read_to_string(&d.path).unwrap(), text(2.0));
    }

    /// What another program wrote over a prefab's edits is let go of with them,
    /// as of a scene: said, and taken when it is written again.
    #[test]
    fn a_prefab_lets_go_of_a_refused_text() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, text) = lamp(dir.path());
        raise(&mut d);
        std::fs::write(&d.path, text(5.0)).unwrap();
        let path = d.path.clone();
        assert!(matches!(d.outside(&path), Outside::Left(_)));
        assert!(!d.takes_now(&path));
        assert!(d.undo());
        assert_eq!(d.news.len(), 1, "{:?}", d.news);
        assert!(d.takes_now(&path));
    }

    /// A document that moved is unsaved: nothing is where it is, and when it
    /// goes back, the file it had may be gone.
    #[test]
    fn a_document_that_moved_to_no_file_is_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _) = lamp(dir.path());
        assert!(!d.dirty());
        let old = d.path.clone();
        d.is_at(dir.path().join("new.prefab.ron"));
        assert!(d.dirty());
        d.is_at(old.clone());
        assert!(!d.dirty());
        d.is_at(dir.path().join("new.prefab.ron"));
        std::fs::remove_file(&old).unwrap();
        d.is_at(old);
        assert!(d.dirty());
    }

    #[test]
    fn prefab_docs_serialize_as_prefabs() {
        let p = Prefab::new(Entity::new("lamp"));
        let d = Doc::prefab(
            "prefabs/lamp".into(),
            PathBuf::from("p.prefab.ron"),
            &p,
            String::new(),
        );
        assert!(d.is_prefab());
        assert_eq!(Prefab::from_ron(&d.to_text()).unwrap(), p);
    }
}
