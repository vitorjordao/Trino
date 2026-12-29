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

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use trino_scene::clip::Refs;
use trino_scene::{Entity, Prefab, Scene};

use crate::changes::{Difference, Patch, Places, Tracked, carry, diff, new_rev};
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

/// Another program's text for the file of a document, which did not take it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Theirs {
    No,
    /// It was refused over edits that are still there, and the person told so.
    Told,
    /// Those edits are gone. What is saved next has nothing to do with them, and
    /// the person must be told again.
    Untold,
    /// The same, from the start: it was refused as it can not be read.
    Unread,
    /// A save of a document without edits was refused, and said that the next one
    /// is not. (Refused with edits, the person is [told](Theirs::Told) of those.)
    Warned,
}

/// A scene the edited one is compared with, and where they may differ.
struct Mark {
    scene: Scene,
    places: Places,
    /// Where they do, as of the last [`Doc::sync`]: one place of them all.
    differs: Option<Difference>,
}

impl Mark {
    fn new(scene: &Scene) -> Mark {
        Mark {
            scene: scene.clone(),
            places: Places::default(),
            differs: None,
        }
    }

    /// Ask again, `now` being the scene, which may differ in `places` too.
    fn look(&mut self, now: &mut Scene, places: &Places) {
        self.places.merge(places);
        let still = self.differs.as_ref();
        if !still.is_some_and(|d| d.holds(now, &mut self.scene)) {
            self.differs = self.places.difference(now, &mut self.scene);
        }
    }

    /// It becomes `now`, by changing only what differs. What comes back
    /// takes it from there to what it was.
    fn catch_up(&mut self, now: &mut Scene) -> Patch {
        let patch = diff(&mut self.scene, now, &self.places);
        self.places = Places::default();
        self.differs = None;
        patch.apply(&mut self.scene)
    }
}

/// What a step did besides its scene: to a prefab's file, which had one text
/// and has another.
#[derive(Clone, Debug, PartialEq)]
pub struct Beside {
    pub logical: String,
    pub file: PathBuf,
    /// The text it had and has; `None`: there was no file.
    pub was: Option<String>,
    pub now: Option<String>,
    /// What the library had of it before the step: for a `was` that does not
    /// open, which is put back as text all the same.
    pub known: Option<Box<Prefab>>,
}

impl Beside {
    fn back(self) -> Beside {
        let (was, now) = (self.now, self.was);
        Beside { was, now, ..self }
    }
}

/// An undo or redo step: what takes the scene there, the selection it had
/// there, and what it did besides (from `now`, it goes to `was`).
type Step = (Patch, Option<Vec<usize>>, Option<Beside>);

pub struct Doc {
    pub kind: DocKind,
    pub path: PathBuf,
    pub scene: Tracked,
    pub sel: Selection,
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
    saved: Mark,
    /// The active entity of the committed scene: the last one before the edit
    /// in flight, by its path before it.
    before: Option<Vec<usize>>,
    /// How many times an edit has ended, an undo or a redo too.
    pub edits: u64,
    /// File text we last wrote/read (echo guard for the file watcher).
    pub disk_text: Arc<str>,
    theirs: Theirs,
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
            committed: Mark::new(&scene),
            saved: Mark::new(&scene),
            scene: Tracked::new(scene),
            sel: Selection::default(),
            moving: false,
            before: None,
            edits: 0,
            disk_text: disk_text.into(),
            theirs: Theirs::No,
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
            mark.look(now, &places);
        }
        #[cfg(test)]
        self.check();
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
                assert_eq!(mark.differs.is_some(), mark.scene != self.scene);
            }
        }
    }

    /// Does the scene differ from `mark`, edits not synced yet included?
    fn differs(&self, mark: &Mark) -> bool {
        if self.scene.touched().is_empty() {
            mark.differs.is_some()
        } else {
            *self.scene != mark.scene
        }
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

    /// Drop selections that no longer point at an entity, or at a part of an
    /// instance ([`crate::parts`], which knows whether it has it).
    fn prune_selection(&mut self) {
        let scene = &self.scene;
        let there = |p: &[usize]| match crate::parts::split(p) {
            Some((instance, _)) => scene.get(instance).is_some_and(|e| e.prefab.is_some()),
            None => scene.get(p).is_some(),
        };
        self.sel.retain(there);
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

    pub fn dirty(&self) -> bool {
        self.differs(&self.saved)
    }

    /// The text a save writes. What didn't change since the file was read
    /// keeps its lines: its comments and layout too.
    pub fn to_text(&self) -> String {
        text_of(&self.kind, &self.scene, &self.disk_text)
    }

    /// Edits kept from a session that died, over the file as it is: an
    /// undoable step, and unsaved.
    pub fn recover(&mut self, scene: Scene) {
        self.commit(true);
        *self.scene = scene;
        self.sync();
        self.push_undo();
        self.prune_selection();
    }

    /// The file has another program's text now, and the document does not take
    /// it: it has unsaved edits, or the text can not be read.
    pub fn refuse(&mut self) {
        self.theirs = match self.dirty() {
            true => Theirs::Told,
            false => Theirs::Unread,
        };
    }

    /// The file has the document's own text after all.
    pub fn refuse_nothing(&mut self) {
        self.theirs = Theirs::No;
    }

    /// Would the text that was refused be taken now, if it came again?
    pub fn takes_now(&self) -> bool {
        !matches!(self.theirs, Theirs::No | Theirs::Unread) && !self.dirty()
    }

    /// Once a frame: have the edits a text was refused over just gone? What is
    /// shown is not what the file has, then, and nothing says so.
    pub fn left_untold(&mut self) -> bool {
        let gone = self.theirs == Theirs::Told && !self.dirty();
        if gone {
            self.theirs = Theirs::Untold;
        }
        gone
    }

    /// How what another program wrote gets here, for the end of a sentence.
    pub fn how_to_load(&self) -> &'static str {
        if !self.path.exists() {
            return "the file is gone since, and File › Save makes it again";
        }
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        match crate::app::parse_doc(&self.kind, &text) {
            Ok(_) => "File › Revert loads what the file has",
            Err(_) => "what the file has can not be read until it is corrected",
        }
    }

    /// May a save write over what the file has? Not over another program's text
    /// that the person was not told a save replaces, and only when it is a save
    /// they asked for. The error tells them.
    pub fn may_write(&mut self, by: Saving) -> Result<(), String> {
        let how = match (self.theirs, by) {
            (Theirs::No, _) | (Theirs::Told | Theirs::Warned, Saving::Asked) => return Ok(()),
            (_, Saving::Asked) => "Save again to replace them",
            (_, Saving::OnTheWay) => "File › Save replaces them",
        };
        self.theirs = match self.dirty() {
            true => Theirs::Told,
            false => Theirs::Warned,
        };
        Err(format!(
            "{} has another program's changes, which are not in what is shown here. {how}; {}",
            self.path.display(),
            self.how_to_load()
        ))
    }

    /// Be the document of another file from now on, as nobody's text is there.
    /// Returns what takes it back.
    pub fn move_file(&mut self, path: PathBuf) -> impl FnOnce(&mut Doc) + use<> {
        let path = std::mem::replace(&mut self.path, path);
        let theirs = std::mem::replace(&mut self.theirs, Theirs::No);
        move |doc| (doc.path, doc.theirs) = (path, theirs)
    }

    /// Write to disk; returns the comments of the file the new text lacks. The
    /// only way there is, so that no save forgets what [`refuse`](Self::refuse)
    /// was told.
    pub fn save(&mut self, by: Saving) -> Result<Vec<String>, String> {
        self.may_write(by).map_err(|e| format!("not saved: {e}"))?;
        if let DocKind::Prefab { logical, variant } = &self.kind {
            // (The watcher may not have said so yet: a text that can not be
            // read is not replaced in silence, as one it told of is not.)
            if self.theirs == Theirs::No
                && let Err(e) = crate::app::prefab_text(&self.path)
            {
                self.theirs = match self.dirty() {
                    true => Theirs::Told,
                    false => Theirs::Warned,
                };
                return Err(format!("not saved: {e}\nSave again to replace it"));
            }
            // (It may be the other since it was opened.)
            let there = std::fs::read_to_string(&self.path).unwrap_or_default();
            if let Ok(there) = Prefab::from_ron(&there) {
                same_sort(logical, *variant, &there)
                    .map_err(|e| format!("not saved: {e}. Undo the edits here to leave it"))?;
            }
        }
        let text = self.to_text();
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.path, &text)
            .map_err(|e| format!("cannot write {}: {e}", self.path.display()))?;
        let lost = trino_scene::lost_comments(&self.disk_text, &text);
        self.disk_text = text.into();
        self.theirs = Theirs::No;
        self.sync();
        let _ = self.saved.catch_up(self.scene.take_touched().1);
        Ok(lost)
    }

    /// Replace content from disk (external edit), as an undoable step.
    pub fn reload_from(&mut self, scene: Scene, text: String) {
        // (An edit is of every entity selected: one that has the place of
        // another now is not one of them.)
        let name_of = |s: &Scene, p: &[usize]| s.get(p).map(|e| e.name.clone());
        let others = self.sel.others().iter();
        let others: Vec<_> = others
            .map(|p| (p.clone(), name_of(&self.scene, p)))
            .collect();
        *self.scene = scene;
        self.sync();
        self.push_undo();
        let _ = self.saved.catch_up(self.scene.take_touched().1);
        self.disk_text = text.into();
        let now = &self.scene;
        let same = |(p, name): &(Vec<usize>, _)| *name == name_of(now, p);
        let others = others.into_iter().filter(same).map(|(p, _)| p).collect();
        self.sel.set(self.sel.active().cloned(), others);
        self.theirs = Theirs::No;
        self.prune_selection();
    }

    /// The scene as it is becomes the committed one, the way back a step.
    fn push_undo(&mut self) {
        self.edits += 1;
        let back = self.committed.catch_up(self.scene.take_touched().1);
        let beside = self.beside.take();
        let before = std::mem::replace(&mut self.before, self.sel.active().cloned());
        self.undo.push((back, before, beside));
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
        if self.committed.differs.is_none() {
            self.before = self.sel.active().cloned();
            return false;
        }
        if !settled {
            return false;
        }
        self.push_undo();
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
        let (back, selected, beside) = self.go(step);
        self.undo.push((back.then(edit), selected, beside));
        true
    }

    /// Take the scene, all of it committed, where `step` leads. What comes
    /// back leads here.
    fn go(&mut self, (patch, selected, beside): Step) -> Step {
        self.edits += 1;
        self.asked = beside.clone();
        let beside = beside.map(Beside::back);
        let back = (self.scene.apply(patch), self.sel.active().cloned(), beside);
        self.sync();
        let _ = self.committed.catch_up(self.scene.take_touched().1);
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

    /// What each save does to another program's text that was refused, by what
    /// the person knows of it.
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
        let write = |d: &Doc| std::fs::write(&d.path, "theirs").unwrap();
        let there = |d: &Doc| std::fs::read_to_string(&d.path).unwrap() == "theirs";

        // Told of it over the edits it was refused for.
        edit(&mut d);
        write(&d);
        d.refuse();
        assert!(!d.takes_now() && !d.left_untold());
        for _ in 0..2 {
            assert!(d.save(OnTheWay).unwrap_err().contains("File › Save"));
        }
        assert!(there(&d));
        // A write that fails leaves it refused.
        std::fs::remove_file(&d.path).unwrap();
        std::fs::create_dir(&d.path).unwrap();
        assert!(d.save(Asked).unwrap_err().contains("cannot write"));
        std::fs::remove_dir(&d.path).unwrap();
        write(&d);
        assert!(d.save(OnTheWay).is_err() && there(&d));
        d.save(Asked).unwrap();
        assert!(!there(&d));
        d.save(OnTheWay).unwrap();

        // Those gone, said once, with other edits and with none.
        for edits in [true, false] {
            edit(&mut d);
            write(&d);
            d.refuse();
            assert!(d.undo());
            assert!(d.left_untold() && !d.left_untold() && d.takes_now());
            if edits {
                edit(&mut d);
            }
            assert!(d.save(Asked).unwrap_err().contains("Save again"));
            assert!(there(&d) && !d.left_untold());
            assert_eq!(d.takes_now(), !edits, "until it is replaced");
            if edits {
                // It was said of these edits. Gone too, it is said again.
                assert!(d.undo() && d.left_untold());
                edit(&mut d);
                assert!(d.save(Asked).is_err());
            }
            assert!(d.save(OnTheWay).is_err() && there(&d));
            d.save(Asked).unwrap();
            assert!(!there(&d) && !d.takes_now());
        }

        // One that can not be read is not taken however often it comes.
        write(&d);
        d.refuse();
        assert!(!d.takes_now() && !d.left_untold());
        assert!(d.save(Asked).is_err() && there(&d));

        // Under another name it is not in the way; back, it is, as it was.
        d.refuse();
        let here = d.path.clone();
        std::fs::write(dir.path().join("file"), "x").unwrap();
        let back = d.move_file(dir.path().join("file/y.scene.ron"));
        let failed = d.save(Asked).unwrap_err();
        assert!(!failed.contains("another program"), "{failed}");
        back(&mut d);
        assert_eq!(d.path, here);
        assert!(d.save(Asked).is_err() && there(&d));
        let _ = d.move_file(dir.path().join("z.scene.ron"));
        d.save(OnTheWay).unwrap();
        assert!(std::fs::read_to_string(here).unwrap() == "theirs");

        // Revert is offered for what it can load.
        for (text, revert) in [("theirs", false), (&*Scene::new("theirs").to_ron(), true)] {
            std::fs::write(&d.path, text).unwrap();
            d.refuse();
            let said = d.save(Asked).unwrap_err();
            assert_eq!(said.contains("File › Revert"), revert, "{said}");
            assert_eq!(said.contains("until it is corrected"), !revert, "{said}");
            assert!(!said.contains("edits"), "there are none: {said}");
        }
        // Of a prefab, what a prefab's file can have.
        let mut p = Doc::scene(
            dir.path().join("p.prefab.ron"),
            Scene::new("p"),
            String::new(),
        );
        p.kind = DocKind::Prefab {
            logical: "prefabs/p".into(),
            variant: false,
        };
        let text = Prefab::new(Entity::new("p")).to_ron();
        for (text, revert) in [(text, true), (Scene::new("theirs").to_ron(), false)] {
            std::fs::write(&p.path, text).unwrap();
            assert_eq!(p.how_to_load().contains("File › Revert"), revert);
        }
        // Gone since: nothing to correct.
        std::fs::remove_file(&d.path).unwrap();
        d.refuse();
        let said = d.save(Asked).unwrap_err();
        assert!(said.contains("File › Save makes it again"), "{said}");

        // Its own text again, or theirs taken: nothing is in the way.
        for take in [true, false] {
            write(&d);
            d.refuse();
            match take {
                true => d.reload_from(Scene::new("theirs"), "theirs".into()),
                false => d.refuse_nothing(),
            }
            d.save(OnTheWay).unwrap();
        }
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
