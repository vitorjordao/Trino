//! A level in several files (issue #337, ADR 0105), as the editor holds it:
//! one document, whose scene has every file's roots ([`Entity::part`] says
//! whose each is), and what each part's file said when it was last read or
//! written. A save writes the files that changed and no other.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use trino_scene::level::{self, Level, Part, part_file, part_name_problem, read_part};
use trino_scene::{Entity, Scene};

use crate::doc::{Doc, DocKind, text_of};

/// The parts' files by name, those taken off the list too: an undo brings
/// them back. (Shared with the copies an autosave takes.)
pub type Files = Arc<BTreeMap<String, Part>>;

/// A file whose text a save writes.
pub struct Changed<'a> {
    pub file: PathBuf,
    /// The part it is; none for the document's own file.
    pub part: Option<&'a str>,
    /// The text it has.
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

/// What a save of the document at `path` writes: its own file, and of a level
/// in several files those whose text is another now, its own last (it never
/// lists a part that has no file yet).
pub fn changed<'a>(
    kind: &DocKind,
    path: &Path,
    scene: &'a Scene,
    disk_text: &'a str,
    files: &'a Files,
) -> Vec<Changed<'a>> {
    let own = |text| Changed {
        file: path.to_path_buf(),
        part: None,
        was: disk_text,
        text,
    };
    if scene.parts.is_empty() {
        return vec![own(text_of(kind, scene, disk_text))];
    }
    // (A file somebody deleted, or a level saved under another name.)
    let gone = |file: &Path| !file.is_file();
    let parts = scene.parts.iter().enumerate();
    let parts = parts.filter_map(|(i, name)| {
        let part = files.get(name)?;
        let same = || (part.broken.is_none() && gone(&part.file)).then(|| part.text.clone());
        Some(Changed {
            file: part.file.clone(),
            part: Some(name),
            was: &part.text,
            text: part.new_text(scene, i).or_else(same)?,
        })
    });
    let mut out: Vec<Changed> = parts.collect();
    let same = || gone(path).then(|| disk_text.to_string());
    out.extend(level::own_text(scene, disk_text).or_else(same).map(own));
    out
}

/// `level` as the parts of a document.
pub fn files_of(level: Level) -> (Scene, Files) {
    let names = level.scene.parts.iter().cloned();
    let files = names.zip(level.parts).collect();
    (level.scene, Arc::new(files))
}

/// The number [`Entity::part`] gives to part `i` (from 0).
fn mark(i: usize) -> u16 {
    i as u16 + 1
}

fn marked(mut entities: Vec<Entity>, i: usize) -> Vec<Entity> {
    entities.iter_mut().for_each(|e| e.part = mark(i));
    entities
}

/// What a level's own file has, the parts still listed.
fn own_scene(scene: &Scene) -> Scene {
    let mut own = scene.clone();
    own.entities.retain(|e| e.part == 0);
    own
}

impl Doc {
    /// The scene whose own file is `path`, with `text`, and its parts from
    /// disk.
    pub fn open(path: PathBuf, text: String) -> Result<Doc, String> {
        let (scene, files) = files_of(Level::open(&path, &text)?);
        let mut doc = Doc::scene(path, scene, text);
        doc.files = files;
        Ok(doc)
    }

    /// Part `i` (from 0), as its file has it.
    pub fn part(&self, i: usize) -> Option<&Part> {
        self.files.get(self.scene.parts.get(i)?)
    }

    /// Which part of the level `file` is, from 0.
    fn part_at(&self, file: &Path) -> Option<usize> {
        let named = |n: &String| self.files.get(n).is_some_and(|p| p.file == file);
        self.scene.parts.iter().position(named)
    }

    /// Is `file` this document's, its own or a part's?
    pub fn holds(&self, file: &Path) -> bool {
        self.path == file || self.part_at(file).is_some()
    }

    /// Its own file and those of its parts.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        let parts = self.scene.parts.iter().filter_map(|n| self.files.get(n));
        std::iter::once(&*self.path).chain(parts.map(|p| &*p.file))
    }

    /// Why a part that has a problem is not in the level.
    pub fn broken_parts(&self) -> Vec<String> {
        let parts = self.scene.parts.iter().filter_map(|n| self.files.get(n));
        parts.filter_map(|p| p.broken.clone()).collect()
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

    /// The files a save has something for.
    pub fn unsaved(&self) -> Vec<PathBuf> {
        match self.dirty() {
            true => self.changed().into_iter().map(|c| c.file).collect(),
            false => Vec::new(),
        }
    }

    /// Does `file`, one of this document's, lack edits?
    pub fn edited(&self, file: &Path) -> bool {
        self.dirty() && self.changed().iter().any(|c| c.file == file)
    }

    /// The text `file`, one of this document's, had when it was last read or
    /// written.
    pub fn text_on_disk(&self, file: &Path) -> Option<&str> {
        match self.part_at(file) {
            _ if self.path == file => Some(&self.disk_text),
            Some(i) => self.part(i).map(|p| &*p.text),
            None => None,
        }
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
        let file = part
            .and_then(|i| self.part(i))
            .map_or(&*self.path, |p| &*p.file);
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
        let mut parts = Vec::with_capacity(self.scene.parts.len());
        for name in &self.scene.parts {
            let part = self.files.get(name).cloned();
            let part = part.ok_or_else(|| format!("part `{name}` was not read"))?;
            if let Some(why) = part.broken {
                return Err(why);
            }
            parts.push(part);
        }
        let scene = self.scene.clone();
        Ok(Level { scene, parts }.flat())
    }

    /// The level whose own file says `own`: with the parts as they are in
    /// `from`, and from disk those that are not there and the one in `again`.
    fn joined(
        &self,
        from: &Scene,
        mut own: Scene,
        again: Option<&str>,
    ) -> Result<(Scene, Files), String> {
        let mut files = self.files.clone();
        let names = own.parts.clone();
        for (i, name) in names.iter().enumerate() {
            let here = from.parts.iter().position(|n| n == name);
            let here = here.filter(|_| again != Some(name) && self.files.contains_key(name));
            let entities = match here {
                Some(old) => {
                    let roots = from.entities.iter();
                    roots.filter(|e| e.part == mark(old)).cloned().collect()
                }
                None => {
                    let (part, entities) = read_part(&self.path, &names, i);
                    if let (Some(why), true) = (&part.broken, again == Some(name)) {
                        return Err(why.clone());
                    }
                    Arc::make_mut(&mut files).insert(name.clone(), part);
                    entities
                }
            };
            own.entities.extend(marked(entities, i));
        }
        Ok((own, files))
    }

    /// `file`, one of this document's, has another text on disk now: an
    /// undoable step, and saved, while edits of its other files stay unsaved.
    /// A text that is no scene changes nothing.
    pub fn reload_file(&mut self, file: &Path, text: &str) -> Result<(), String> {
        let part = self.part_at(file).filter(|_| self.path != file);
        let part = part.map(|i| self.scene.parts[i].clone());
        let own = match part {
            Some(_) => None,
            None => Some(crate::app::parse_doc(&self.kind, text)?),
        };
        let with = |from: &Scene| {
            let own = own.clone().unwrap_or_else(|| own_scene(from));
            self.joined(from, own, part.as_deref())
        };
        let (scene, files) = with(&self.scene)?;
        let saved = match self.dirty() {
            true => Some(with(self.saved_scene())?.0),
            false => None,
        };
        let text = match part {
            Some(_) => self.disk_text.to_string(),
            None => text.to_string(),
        };
        self.files = files;
        self.reload_from(scene, text);
        if let Some(saved) = saved {
            self.compare_with(&saved);
        }
        Ok(())
    }

    /// All its files as they are on disk, `text` being its own.
    pub fn revert(&mut self, text: String) -> Result<(), String> {
        if self.is_prefab() {
            let scene = crate::app::parse_doc(&self.kind, &text)?;
            self.reload_from(scene, text);
            return Ok(());
        }
        let (scene, read) = files_of(Level::open(&self.path, &text)?);
        // (Those not on the list any more stay for the undo.)
        let read = Arc::unwrap_or_clone(read);
        Arc::make_mut(&mut self.files).extend(read);
        self.reload_from(scene, text);
        Ok(())
    }

    /// Edits of the document's own file (`part`: none) or of one of its parts,
    /// kept from a session that died: an undoable step, and unsaved.
    pub fn recover_file(&mut self, part: Option<&str>, kept: Scene) -> Result<(), String> {
        let Some(name) = part else {
            let (scene, files) = self.joined(&self.scene, kept, None)?;
            self.files = files;
            self.recover(scene);
            return Ok(());
        };
        let listed = self.scene.parts.iter().position(|n| n == name);
        let i = listed.ok_or_else(|| {
            let level = self.path.display();
            format!("{level} does not list the part `{name}` any more")
        })?;
        let mut scene = self.scene.clone();
        scene.entities.retain(|e| e.part != mark(i));
        let mut own = kept;
        let entities = std::mem::take(&mut own.entities);
        scene.entities.extend(marked(entities, i));
        scene.entities.sort_by_key(|e| e.part);
        let file = part_file(&self.path, name);
        // (It may have had no file yet, or one that is broken by now.)
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let part = Part {
            file,
            text,
            own,
            broken: None,
        };
        Arc::make_mut(&mut self.files).insert(name.to_string(), part);
        self.recover(scene);
        Ok(())
    }

    /// Another part of the level: the scene its file has, or an empty one
    /// when there is no such file (a save makes it).
    pub fn add_part(&mut self, name: &str) -> Result<(), String> {
        let i = self.scene.parts.len();
        if let Some(why) = self.part_problem(name) {
            return Err(why);
        }
        let mut names = self.scene.parts.clone();
        names.push(name.to_string());
        let file = part_file(&self.path, name);
        let (part, entities) = if file.exists() {
            read_part(&self.path, &names, i)
        } else {
            let part = Part {
                file,
                text: String::new(),
                own: Scene::new(name.rsplit('/').next().unwrap_or(name)),
                broken: None,
            };
            (part, Vec::new())
        };
        if let Some(why) = part.broken {
            return Err(why);
        }
        Arc::make_mut(&mut self.files).insert(name.to_string(), part);
        let scene = &mut *self.scene;
        scene.parts = names;
        scene.entities.extend(marked(entities, i));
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
            false => None,
        })
    }

    /// Take part `i` (from 0) and its entities off the level. Its file stays,
    /// so what it lacks would be lost: save first.
    pub fn remove_part(&mut self, i: usize) -> Result<(), String> {
        let name = self.scene.parts.get(i).cloned();
        let name = name.ok_or("no such part")?;
        let edited = self
            .part(i)
            .is_some_and(|p| p.new_text(&self.scene, i).is_some());
        if edited {
            return Err(format!("save first: `{name}` has edits its file lacks"));
        }
        let scene = &mut *self.scene;
        scene.parts.remove(i);
        scene.entities.retain(|e| e.part != mark(i));
        let later = scene.entities.iter_mut().filter(|e| e.part > mark(i));
        later.for_each(|e| e.part -= 1);
        self.away.remove(&name);
        self.select_only(None);
        Ok(())
    }

    /// The entities at `paths` as roots of the file `whose` (0: the level's
    /// own); a child among them leaves its parent. They stay selected.
    pub fn move_to_part(&mut self, paths: &[Vec<usize>], whose: usize) -> Result<(), String> {
        if whose > 0 {
            self.writable(whose - 1)?;
        }
        // (An entity under another one of them goes with it.)
        let under = |p: &[usize]| paths.iter().any(|a| a.len() < p.len() && p.starts_with(a));
        let mut tops: Vec<Vec<usize>> = paths.iter().filter(|p| !under(p)).cloned().collect();
        // The children out first, the last first: none is in another's way,
        // and every root stays where it is.
        tops.sort();
        let (roots, children): (Vec<_>, Vec<_>) = tops.into_iter().partition(|p| p.len() == 1);
        let mut moved = roots;
        for path in children.iter().rev() {
            moved.extend(self.scene.reparent(path, None));
        }
        for path in &moved {
            if self.whose(path) != whose
                && let Some(e) = self.scene.get_mut(path)
            {
                e.part = whose as u16;
            }
        }
        self.select_many(moved);
        Ok(())
    }

    /// Can part `i` take entities?
    fn writable(&self, i: usize) -> Result<(), String> {
        let name = self.scene.parts.get(i).ok_or("no such part")?;
        match self.part(i) {
            Some(p) => p.broken.clone().map_or(Ok(()), Err),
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

    /// Put part `i` (from 0) away, or bring it back: what the views draw and
    /// pick, and nothing the files say.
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

    /// An undo or redo took the list of parts from `before` to what it is. The
    /// file of a part that is back may have changed while nobody followed it:
    /// a save says what is here over what it has now.
    pub(crate) fn listed_again(&mut self, before: &[String]) {
        let back = self.scene.parts.iter().filter(|n| !before.contains(n));
        for name in back {
            let part = self.files.get(name);
            let Some(now) = part.and_then(|p| std::fs::read_to_string(&p.file).ok()) else {
                continue;
            };
            if let Some(part) = Arc::make_mut(&mut self.files).get_mut(name) {
                part.text = now;
            }
        }
    }

    /// The asset groups the level needs, its parts' too.
    pub fn groups(&self) -> Vec<String> {
        let mut out = trino_asset_pipeline::groups::scene_groups(&self.scene);
        self.more_groups(&mut out);
        out
    }

    /// Those the parts' own files require.
    fn more_groups(&self, out: &mut Vec<String>) {
        for part in self.scene.parts.iter().filter_map(|n| self.files.get(n)) {
            for group in &part.own.requires {
                if !out.contains(group) {
                    out.push(group.clone());
                }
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
            self.doc.reload_file(&self.file(name), text)
        }

        /// The files a save wrote.
        fn save(&mut self) -> Vec<String> {
            let written = self.doc.save().unwrap();
            for w in &written {
                assert_eq!(*w.text, *std::fs::read_to_string(&w.file).unwrap());
            }
            assert!(!self.doc.dirty());
            assert!(self.doc.save().unwrap().is_empty(), "nothing left to write");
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
        assert!(isle.doc.save().unwrap().is_empty());

        isle.nudge("bell");
        assert_eq!(isle.unsaved(), ["north"]);
        assert!(isle.doc.edited(&isle.file("north")) && !isle.doc.edited(&isle.file("isle")));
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

        // A text that is no scene changes nothing.
        let mut isle = Isle::new();
        let e = isle.outside("north", "(version: 11, nam").unwrap_err();
        assert!(e.contains("north"), "{e}");
        assert!(isle.outside("isle", "(").is_err());
        assert_eq!(isle.roots()[1], (1, "tower"));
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
        // Changed while nobody followed it: undone and saved, it says what is
        // here.
        std::fs::write(isle.file("north"), NORTH.replace("bell", "gong")).unwrap();
        assert!(isle.doc.undo());
        assert_eq!(isle.roots()[1], (1, "tower"));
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
}
