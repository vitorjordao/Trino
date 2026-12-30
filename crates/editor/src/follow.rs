//! Renaming and moving with the references following (issue #357, ADR 0112).
//!
//! `trino_scene::follow` says what changes. This writes it in the same edit as
//! the rename or the move, so one undo takes back both, says how many
//! references changed, and names the other files that still have an old path.
//!
//! The Inspector's name field writes each letter as it is typed, and the
//! references follow once, when the typing ends ([`Naming`]).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use trino_scene::follow::{Follow, Reshape, plan, still_names, still_names_part};
use trino_scene::level::{listed_parts, part_file, real_file};
use trino_scene::{Entity, Library, Scene};

use crate::app::App;
use crate::doc::DocKind;
use crate::log::Level;
use crate::parts::split;

/// The name field of the Inspector while it is typed in.
pub struct Naming {
    /// The document ([`crate::doc::Doc::id`]).
    pub doc: u64,
    pub field: eframe::egui::Id,
    /// Whose name it is; empty until the Inspector has drawn.
    pub path: Vec<usize>,
    /// The name it had when the typing began.
    pub was: String,
    /// The name last typed: what is at `path` with another is not the one.
    pub now: String,
}

impl App {
    /// Give the entity, or the added part, at `path` `name`, the references to
    /// it and to what is under it following. Refused, with why, when one would
    /// name something else afterwards.
    pub fn rename(&mut self, path: &[usize], name: &str) {
        let done = self.edit_open(path, |app, at| {
            app.follow(Reshape::Rename { path: at, name })?;
            if let Some(mut e) = app.doc.scene.own(at) {
                e.name = name.to_string();
            }
            Ok(())
        });
        match done {
            Ok(()) => self.say_followed(),
            Err(why) => {
                self.followed = None;
                self.log.toast(Level::Error, why);
            }
        }
    }

    /// Write what `edit` changes of the references, before it is done: the
    /// paths in it are the scene's as it is now. What is left to say of it is
    /// said by [`say_followed`](Self::say_followed), once the edit is in.
    pub(crate) fn follow(&mut self, edit: Reshape) -> Result<(), String> {
        let refs = self.doc.refs();
        let follow = plan(&self.doc.scene, edit, refs, &self.lib).map_err(|why| why.to_string())?;
        for (i, path) in follow.holders().enumerate() {
            if let Some(mut e) = self.doc.scene.own(path) {
                follow.write(i, &mut e);
            }
        }
        self.followed = Some(follow);
        Ok(())
    }

    /// Say what the last edit did with the references.
    pub(crate) fn say_followed(&mut self) {
        let Some(follow) = self.followed.take() else {
            return;
        };
        match follow.count() {
            0 => (),
            1 => self.log.info("1 reference follows"),
            n => self.log.info(format!("{n} references follow")),
        }
        if !follow.gained.is_empty() {
            let some = follow.gained.iter().take(3);
            let some: Vec<_> = some.map(|(h, r)| format!("`{r}` of `{h}`")).collect();
            let more = match follow.gained.len() - some.len() {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            self.log.warn(format!(
                "a reference that named nothing, or two, has a target now: {}{more}",
                some.join(", ")
            ));
        }
        if follow.moved.is_empty() {
            return;
        }
        let files = self.naming_elsewhere(&follow);
        if !files.is_empty() {
            let files: Vec<_> = files.iter().map(|f| f.display().to_string()).collect();
            let old: Vec<_> = follow.moved.iter().take(3).map(|m| &m.0[..]).collect();
            let more = match follow.moved.len() - old.len() {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            self.log.toast(
                Level::Warn,
                format!(
                    "`{}`{more} is still named by the old path in: {}",
                    old.join("`, `"),
                    files.join(", ")
                ),
            );
        }
    }

    /// The other files that name what `follow` moved by the path it had. They
    /// are not changed: a scene that is not open and a prefab are somebody
    /// else's to write.
    fn naming_elsewhere(&self, follow: &Follow) -> Vec<PathBuf> {
        let (lib, moved) = (&*self.lib, &follow.moved[..]);
        let scenes = crate::scenes::list_cached(&self.project.root);
        // (A file that names it has its name in it: only such a one is parsed.)
        let may = |text: &str| {
            let mut names = moved.iter().filter_map(|m| m.0.rsplit('/').next());
            names.any(|n| text.contains(n))
        };
        let mut found = BTreeSet::new();
        if let DocKind::Prefab { logical, .. } = &self.doc.kind {
            let says = |entities: &[Entity]| {
                let mut all = moved.iter();
                all.any(|(from, to)| still_names_part(entities, logical, from, to, lib))
            };
            for file in scenes {
                let Ok(text) = std::fs::read_to_string(&file) else {
                    continue;
                };
                let scene = text.contains(logical).then(|| Scene::from_ron(&text));
                if scene.is_some_and(|s| s.is_ok_and(|s| says(&s.entities))) {
                    found.insert(file);
                }
            }
            for (name, prefab) in &lib.prefabs {
                if name != logical && says(std::slice::from_ref(&prefab.root)) {
                    found.insert(Library::prefab_file(Path::new(""), name));
                }
            }
            return found.into_iter().collect();
        }

        let mut used = BTreeSet::new();
        prefabs_in(&self.doc.scene.entities, lib, &mut used);
        for name in used {
            let prefab = lib.prefabs.get(&name);
            if prefab.is_some_and(|p| still_names(std::slice::from_ref(&p.root), moved, lib)) {
                found.insert(Library::prefab_file(Path::new(""), &name));
            }
        }
        // A part that did not open was not rewritten.
        for (i, name) in self.doc.scene.parts.iter().enumerate() {
            let file = part_file(&self.doc.path, name);
            let out = self.doc.part_out(i).is_some();
            if out && std::fs::read_to_string(&file).is_ok_and(|t| may(&t)) {
                found.insert(file);
            }
        }
        // The levels that have a file of this document: it opened alone, or a
        // part it shares.
        let own: HashSet<PathBuf> = self.doc.paths().map(real_file).collect();
        let says = |file: &Path| {
            let Ok(text) = std::fs::read_to_string(file) else {
                return false;
            };
            match Scene::from_ron(&text) {
                Ok(scene) => may(&text) && still_names(&scene.entities, moved, lib),
                Err(_) => may(&text),
            }
        };
        for file in scenes {
            if own.contains(&real_file(&file)) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let parts = match text.contains("parts") {
                true => listed_parts(&text),
                false => continue,
            };
            let parts: Vec<PathBuf> = parts.iter().map(|p| part_file(&file, p)).collect();
            if !parts.iter().any(|p| own.contains(&real_file(p))) {
                continue;
            }
            let others = parts.iter().filter(|p| !own.contains(&real_file(p)));
            let all = std::iter::once(&file).chain(others);
            found.extend(all.filter(|f| says(f)).cloned());
        }
        found.into_iter().collect()
    }

    /// The typing in the Inspector's name field ended: the references follow
    /// from the name it had to the one it has.
    pub(crate) fn finish_naming(&mut self) {
        let Some(naming) = self.naming.take() else {
            return;
        };
        if naming.doc != self.doc.id() || naming.path.is_empty() || naming.now == naming.was {
            return;
        }
        // (Not one more letter goes into it, and nothing is followed, when the
        // entity at the path is not the one that was typed for.)
        if self.name_at(&naming.path).as_ref() != Some(&naming.now) {
            let (was, now) = (naming.was, naming.now);
            self.log.toast(
                Level::Warn,
                format!(
                    "`{was}` moved while `{now}` was typed for it: the references to `{was}` \
                     were not updated"
                ),
            );
            return;
        }
        // (Asked as the rename it is: from the name it had.)
        self.edit_at(&naming.path, |e| e.name = naming.was);
        self.rename(&naming.path, &naming.now);
    }

    /// Is a part of an instance selected or being named? A prefab read again
    /// may put another one at its path.
    pub(crate) fn names_a_part(&self) -> bool {
        let naming = self.naming.as_ref().map(|n| &n.path);
        let renaming = self.renaming.as_ref().map(|(path, _)| path);
        let active = self.doc.sel.active();
        let mut paths = active.into_iter().chain(naming).chain(renaming);
        paths.any(|p| split(p).is_some())
    }

    /// End what is being named, in the Inspector or in a row of the Hierarchy,
    /// and take the keyboard from the field. For what reads files again, before
    /// it does: a name is of a path, and another may be at it afterwards.
    pub(crate) fn end_typing(&mut self) {
        self.finish_naming();
        if let Some((path, name)) = self.renaming.take() {
            let name = name.trim();
            if !name.is_empty() && self.name_at(&path).is_some_and(|was| was != name) {
                self.rename(&path, name);
            }
        }
        self.leave_name = true;
    }
}

/// The prefabs `entities` have instances of, and those in them.
fn prefabs_in(entities: &[Entity], lib: &Library, used: &mut BTreeSet<String>) {
    for e in entities {
        if let Some(inst) = &e.prefab {
            for o in &inst.overrides {
                prefabs_in(&o.added, lib, used);
            }
            if !used.contains(&inst.path) {
                used.insert(inst.path.clone());
                if let Some(prefab) = lib.prefabs.get(&inst.path) {
                    prefabs_in(std::slice::from_ref(&prefab.root), lib, used);
                }
            }
        }
        prefabs_in(&e.children, lib, used);
    }
}
