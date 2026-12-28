//! The document being edited — a scene, or a prefab opened for editing
//! (Blender-style "edit the source, every instance follows") — with
//! snapshot undo/redo.
//!
//! Undo is diff-free: after each UI frame the app calls [`Doc::commit`];
//! if the scene differs from the last committed snapshot and no pointer
//! button / text field is still active, the old snapshot goes on the undo
//! stack. Drags and typing coalesce into one step automatically, and every
//! edit path (inspector, gizmo, hierarchy, file reload) is covered without
//! per-command bookkeeping. Dirty state compares against the saved snapshot,
//! so undoing back to it makes the document clean again.

use std::path::PathBuf;

use trino_scene::{Entity, Prefab, Scene};

use crate::selection::Selection;

const MAX_UNDO: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub enum DocKind {
    Scene,
    /// Editing `prefabs/<name>` (its root is `scene.entities[0]`).
    Prefab {
        logical: String,
    },
}

pub struct Doc {
    pub kind: DocKind,
    pub path: PathBuf,
    pub scene: Scene,
    pub sel: Selection,
    /// The edit in progress moves things by as much ([`Doc::begin_move`]).
    moving: bool,
    committed: Scene,
    saved: Scene,
    /// How many times an edit has ended, an undo or a redo too.
    pub edits: u64,
    /// File text we last wrote/read (echo guard for the file watcher).
    pub disk_text: String,
    undo: Vec<(Scene, Option<Vec<usize>>)>,
    redo: Vec<(Scene, Option<Vec<usize>>)>,
}

impl Doc {
    pub fn scene(path: PathBuf, scene: Scene, disk_text: String) -> Self {
        Doc {
            kind: DocKind::Scene,
            path,
            committed: scene.clone(),
            saved: scene.clone(),
            scene,
            sel: Selection::default(),
            moving: false,
            edits: 0,
            disk_text,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Open a prefab for editing as a one-root scene.
    pub fn prefab(logical: String, path: PathBuf, prefab: &Prefab, disk_text: String) -> Self {
        let mut scene = Scene::new(logical.clone());
        scene.entities.push(prefab.root.clone());
        let mut doc = Doc::scene(path, scene, disk_text);
        doc.kind = DocKind::Prefab { logical };
        doc.select_only(Some(vec![0]));
        doc
    }

    /// Another number after each edit, and for each document.
    pub fn stamp(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut key = DefaultHasher::new();
        (&self.path, self.edits).hash(&mut key);
        key.finish()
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
        self.committed.get(path)
    }

    /// An edit that moves things by as much, from where they were, has begun:
    /// what was edited until now is a step of its own, so where they were is
    /// what [`before_edit`](Self::before_edit) says. The edit has changed the
    /// entity at `path` already, which was `was` (its children apart).
    pub fn begin_move(&mut self, path: &[usize], was: &Entity) {
        if self.moving {
            return;
        }
        let put = |scene: &mut Scene, e: Entity| {
            let at = scene.get_mut(path)?;
            let children = std::mem::take(&mut at.children);
            Some(std::mem::replace(at, Entity { children, ..e }))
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

    /// Drop selections that no longer point at an entity.
    fn prune_selection(&mut self) {
        let scene = &self.scene;
        self.sel.retain(|p| scene.get(p).is_some());
    }

    pub fn is_prefab(&self) -> bool {
        matches!(self.kind, DocKind::Prefab { .. })
    }

    pub fn title(&self) -> String {
        match &self.kind {
            DocKind::Scene => self.scene.name.clone(),
            DocKind::Prefab { logical } => logical.clone(),
        }
    }

    pub fn dirty(&self) -> bool {
        self.scene != self.saved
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
        self.push_undo();
        self.scene = scene.clone();
        self.committed = scene;
        self.prune_selection();
    }

    /// Write to disk; returns the comments of the file the new text lacks.
    pub fn save(&mut self) -> Result<Vec<String>, String> {
        let text = self.to_text();
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.path, &text)
            .map_err(|e| format!("cannot write {}: {e}", self.path.display()))?;
        let lost = trino_scene::lost_comments(&self.disk_text, &text);
        self.disk_text = text;
        self.saved = self.scene.clone();
        Ok(lost)
    }

    /// Replace content from disk (external edit), as an undoable step.
    pub fn reload_from(&mut self, scene: Scene, text: String) {
        self.push_undo();
        let was = std::mem::replace(&mut self.scene, scene.clone());
        self.committed = scene.clone();
        self.saved = scene;
        self.disk_text = text;
        // (An edit is of every entity selected: one that has the place of
        // another now is not one of them.)
        let name = |s: &Scene, p: &[usize]| s.get(p).map(|e| e.name.clone());
        let now = &self.scene;
        let same = |p: &&Vec<usize>| name(&was, p) == name(now, p);
        let others = self.sel.others().iter().filter(same).cloned().collect();
        self.sel.set(self.sel.active().cloned(), others);
        self.prune_selection();
    }

    fn push_undo(&mut self) {
        self.edits += 1;
        self.undo
            .push((self.committed.clone(), self.sel.active().cloned()));
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Record an undo step if the scene changed and the user is done
    /// interacting (`settled`). Returns true when a step was recorded.
    pub fn commit(&mut self, settled: bool) -> bool {
        self.moving &= !settled;
        if !settled || self.scene == self.committed {
            return false;
        }
        self.push_undo();
        self.committed = self.scene.clone();
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.scene != self.committed
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        // Uncommitted in-flight change: commit it first so it can be redone.
        self.commit(true);
        let Some((scene, sel)) = self.undo.pop() else {
            return false;
        };
        self.edits += 1;
        let here = (self.scene.clone(), self.sel.active().cloned());
        self.redo.push(here);
        self.scene = scene.clone();
        self.committed = scene;
        self.select_only(sel);
        self.prune_selection();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((scene, sel)) = self.redo.pop() else {
            return false;
        };
        self.edits += 1;
        let here = (self.scene.clone(), self.sel.active().cloned());
        self.undo.push(here);
        self.scene = scene.clone();
        self.committed = scene;
        self.select_only(sel);
        self.prune_selection();
        true
    }
}

/// The text of a document over the one its file has ([`Doc::to_text`]).
pub fn text_of(kind: &DocKind, scene: &Scene, disk_text: &str) -> String {
    match kind {
        DocKind::Scene => scene.to_ron_over(disk_text),
        DocKind::Prefab { .. } => {
            let root = scene.entities.first().cloned();
            Prefab::new(root.unwrap_or_else(|| Entity::new("root"))).to_ron_over(disk_text)
        }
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

    #[test]
    fn undo_includes_an_uncommitted_change() {
        let mut d = doc();
        d.scene.entities.push(Entity::new("b"));
        assert!(d.undo());
        assert_eq!(d.scene.entities.len(), 1);
        assert!(d.redo());
        assert_eq!(d.scene.entities.len(), 2);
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
        d.scene.entities.truncate(1);
        d.commit(true);
        assert!(d.undo());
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
        d.save().unwrap();
        assert!(!d.dirty(), "saving makes the document clean");
        let on_disk = std::fs::read_to_string(&d.path).unwrap();
        assert_eq!(on_disk, d.disk_text);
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
        assert!(d.save().is_err());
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
