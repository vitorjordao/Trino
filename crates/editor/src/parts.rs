//! The parts of a prefab instance, selected and edited where they are seen
//! (issue #334, ADR 0103).
//!
//! A part is no entity of the scene: its path is the instance's, then
//! [`PARTS`], then where it is in the tree the instance shows, the prefab's
//! root being `[]`. `Scene::get` finds nothing there, so what knows nothing of
//! parts leaves them alone.
//!
//! What edits entities (the Inspector, the Scene view's tools, the commands on
//! the selection) runs between [`App::open_parts`] and [`App::close_parts`]:
//! the instances with a part in it are unpacked in the scene meanwhile, the
//! parts their first child, and every path is one the scene has. Closed, what
//! was done to the parts is what the instance changes in its prefab. When
//! nothing was done the tree is put away as it is, so a frame in which nobody
//! edits costs two moves for each instance, whatever its size.

use std::collections::HashMap;
use std::ops::Range;

use trino_scene::clip::{Refs, top_level};
use trino_scene::{
    DrawItem, Edited, Entity, Library, Opened, PrefabInstance, Resolved, Scene, prefab_as_scene,
};

use crate::app::{App, Cmd};
use crate::changes::Places;
use crate::log::Level;

/// The step of a path that goes from an instance into its parts.
pub const PARTS: usize = usize::MAX;

/// The path of an entity, or of a part.
type Path = Vec<usize>;

/// The instance a part's path is of, and where in its tree the part is.
/// `None` for the path of an entity.
pub fn split(path: &[usize]) -> Option<(&[usize], &[usize])> {
    let at = path.iter().position(|i| *i == PARTS)?;
    Some((&path[..at], &path[at + 1..]))
}

/// The entity at `path` below `root` (`[]` is `root`).
pub fn below<'a>(root: &'a Entity, path: &[usize]) -> Option<&'a Entity> {
    path.iter().try_fold(root, |e, i| e.children.get(*i))
}

/// The names down to `path` below `root`, each with which of its brothers of
/// that name it is.
fn names(root: &Entity, path: &[usize]) -> Option<Names> {
    let mut at = root;
    let name = |i: &usize| {
        let e = at.children.get(*i)?;
        let same = at.children[..*i].iter().filter(|c| c.name == e.name);
        let nth = same.count();
        at = e;
        Some((e.name.clone(), nth))
    };
    path.iter().map(name).collect()
}

type Names = Vec<(String, usize)>;

/// Where below `root` the entity with these `names` is.
fn find(root: &Entity, names: &[(String, usize)]) -> Option<Path> {
    let mut at = root;
    let step = |(name, nth): &(String, usize)| {
        let named = at.children.iter().enumerate();
        let (i, e) = named.filter(|(_, c)| c.name == *name).nth(*nth)?;
        at = e;
        Some(i)
    };
    names.iter().map(step).collect()
}

/// What a part is to its instance.
#[derive(Clone, Debug, PartialEq)]
pub enum Whose {
    /// The prefab's, which an override names so ([`trino_scene::Override`]).
    Prefab(String),
    /// The instance's own: it, or what it is under, was added.
    Added,
}

/// Whose the entity at `path` in the tree of `inst` is. `None` when the
/// prefab or the part is not there.
pub fn whose(lib: &Library, inst: &PrefabInstance, tree: &Entity, path: &[usize]) -> Option<Whose> {
    let mut theirs = &lib.prefabs.get(&inst.path)?.root;
    let mut at = tree;
    let mut target = String::new();
    for i in path {
        let under = target.trim_matches('/');
        let of = |o: &&trino_scene::Override| o.target.trim_matches('/') == under;
        let added: usize = inst
            .overrides
            .iter()
            .filter(of)
            .map(|o| o.added.len())
            .sum();
        let e = at.children.get(*i)?;
        // (What an instance adds comes after what the prefab has.)
        if *i + added >= at.children.len() {
            return Some(Whose::Added);
        }
        theirs = theirs.children.iter().find(|c| c.name == e.name)?;
        if !target.is_empty() {
            target.push('/');
        }
        target.push_str(&e.name);
        at = e;
    }
    Some(Whose::Prefab(target))
}

/// `path` of the closed scene as it is with the instances `at` open.
fn to_open(path: &[usize], at: &[Path]) -> Path {
    let step = |(d, i): (usize, &usize)| match at.iter().any(|o| *o == path[..d]) {
        true if *i == PARTS => 0,
        true => i.saturating_add(1),
        false => *i,
    };
    path.iter().enumerate().map(step).collect()
}

/// The other way: `open` is where the instances are in the opened scene.
fn to_closed(path: &[usize], open: &[Path]) -> Path {
    let step = |(d, i): (usize, &usize)| match open.iter().any(|o| *o == path[..d]) {
        true if *i == 0 || *i == PARTS => PARTS,
        true => i.saturating_sub(1),
        false => *i,
    };
    path.iter().enumerate().map(step).collect()
}

/// An instance unpacked in its scene, or put away until it is again.
struct Slot {
    /// Where it is, in the closed scene and in the opened one.
    at: Path,
    open_at: Path,
    opened: Opened,
    /// What is not in the scene: its parts when it is closed, what it says of
    /// them when it is open.
    tree: Option<Entity>,
    says: Option<PrefabInstance>,
}

/// The number of a document's content and of the library's.
type Key = (u64, u64, u64);

/// An owner and `from_prefab` for each of some items.
type Labels = Vec<(Path, bool)>;

/// The active part, for the panel that shows it.
#[derive(Clone, Debug)]
pub struct Shown {
    pub instance: Path,
    /// The instance's name, and its prefab.
    pub name: String,
    pub says: PrefabInstance,
    pub whose: Whose,
}

#[derive(Default)]
pub struct Parts {
    key: Key,
    slots: Vec<Slot>,
    /// The items of the instances as they are when these are open, or while
    /// they are, as they were: what opening and closing swap.
    /// (One for each of the two views' scenes.)
    labels: [Vec<(Range<usize>, Labels)>; 2],
    labels_of: Option<crate::kept::Content>,
    in_game: bool,
    marked: bool,
    /// The commands there were, and the selection, before opening.
    cmds: usize,
    before: (Option<Path>, Vec<Path>),
    /// The trees of the instances looked at, and the names down to the parts
    /// that are selected, as of a content.
    trees: (Key, HashMap<Path, Option<Entity>>),
    known: (Key, HashMap<Path, Names>),
    pub shown: Option<Shown>,
    /// How many instances were unpacked from their prefabs.
    pub unpacked: u64,
    /// Why the last edit was refused, of which content, and in which frame.
    refused: Option<(String, Key, u64)>,
}

/// What finds an instance again wherever a command left it: no name or tag
/// holds this character.
fn mark(n: usize) -> String {
    format!("\u{0}open {n}")
}

fn find_mark(list: &[Entity], mark: &str, path: &mut Path) -> bool {
    list.iter().enumerate().any(|(i, e)| {
        path.push(i);
        let here = e.tags.last().is_some_and(|t| t == mark);
        let found = here || find_mark(&e.children, mark, path);
        if !found {
            path.pop();
        }
        found
    })
}

/// Unpack the instance at `path`: its parts are its first child. What it says
/// comes back beside.
fn open(
    scene: &mut Scene,
    lib: &Library,
    refs: Refs,
    path: &[usize],
) -> Result<(Opened, PrefabInstance), String> {
    let entity = scene.get(path).ok_or("the entity is gone")?;
    let says = entity.prefab.clone().ok_or("not a prefab instance")?;
    let mut opened = match refs {
        Refs::Scene => lib.open_instance(scene, path)?,
        // (The references of its document are from its root: the names of the
        // parts are put among them as such.)
        Refs::Prefab => {
            let mut copy = scene.clone();
            let opened = prefab_as_scene(&mut copy, |s| lib.open_instance(s, path))?;
            let tree = copy.get_mut(path).and_then(|e| e.children.pop());
            let entity = scene.get_mut(path).ok_or("the entity is gone")?;
            entity.prefab = None;
            entity.children.extend(tree);
            opened
        }
    };
    let entity = scene.get_mut(path).ok_or("the entity is gone")?;
    entity.children.rotate_right(1);
    opened.at = 0;
    Ok((opened, says))
}

/// Pack it again, what was done to its parts as what it changes in them.
fn close(scene: &mut Scene, lib: &Library, refs: Refs, opened: &Opened) -> Result<Edited, String> {
    if refs == Refs::Scene {
        return lib.close_instance(scene, opened);
    }
    let mut copy = scene.clone();
    let edited = prefab_as_scene(&mut copy, |s| lib.close_instance(s, opened))?;
    if let (Some(e), Some(closed)) = (scene.get_mut(&opened.path), copy.get_mut(&opened.path)) {
        *e = std::mem::replace(closed, Entity::new(""));
    }
    Ok(edited)
}

/// The owners the items of `entity` have when it is an entity like any other
/// at `at`: `resolve` says them of it alone. `None` when they are not `count`.
fn labels(entity: &Entity, lib: &Library, at: &[usize], count: usize) -> Option<Labels> {
    let mut alone = Scene::new("parts");
    alone.entities.push(entity.clone());
    let items = trino_scene::resolve(&alone, lib, 0.0).items;
    let there = |i: DrawItem| ([at, &i.owner[1..]].concat(), i.from_prefab);
    (items.len() == count).then(|| items.into_iter().map(there).collect())
}

/// The part that item `n` of `resolved` is, the instance it is of not being
/// open. `None` for an entity's own.
pub fn of_item(scene: &Scene, lib: &Library, resolved: &Resolved, n: usize) -> Option<Path> {
    let item = resolved.items.get(n).filter(|i| i.from_prefab)?;
    let mut entity = scene.get(&item.owner)?.clone();
    let (tree, _) = lib.expand(entity.prefab.as_ref()?).ok()?;
    entity.prefab = None;
    entity.children.insert(0, tree);
    let all = resolved.under(&item.owner);
    let labels = labels(&entity, lib, &item.owner, all.len())?;
    let part = &labels.get(n - all.start)?.0;
    Some(to_closed(part, std::slice::from_ref(&item.owner)))
}

impl Slot {
    fn put_in(&mut self, scene: &mut Scene) {
        if let Some(e) = scene.get_mut(&self.open_at)
            && let Some(tree) = self.tree.take()
        {
            self.says = e.prefab.take();
            e.children.insert(0, tree);
        }
    }

    /// Nobody touched it: as it was.
    fn put_away(&mut self, scene: &mut Scene) {
        if let Some(e) = scene.get_mut(&self.open_at) {
            self.tree = Some(e.children.remove(0));
            e.prefab = self.says.take();
        }
    }
}

impl Parts {
    /// Give the items of the open instances the owners they have as entities,
    /// or, the second time, their own again.
    fn swap(&mut self, resolved: &mut Resolved, game: Option<&mut Resolved>) {
        let [first, second] = &mut self.labels;
        for (resolved, labels) in [(Some(resolved), first), (game, second)] {
            let Some(resolved) = resolved else { continue };
            for (range, labels) in labels {
                let items = resolved.items.get_mut(range.clone()).into_iter().flatten();
                for (item, (owner, from_prefab)) in items.zip(labels) {
                    std::mem::swap(&mut item.owner, owner);
                    std::mem::swap(&mut item.from_prefab, from_prefab);
                }
            }
        }
    }

    fn forget(&mut self) {
        self.slots.clear();
        self.labels = Default::default();
        self.labels_of = None;
    }
}

/// Those of `paths`, in the order of the tree, that are under no other.
fn outermost(paths: &[Path]) -> impl Iterator<Item = (usize, &Path)> {
    let under = |p: &Path| paths.iter().any(|o| p != o && p.starts_with(o));
    paths.iter().enumerate().filter(move |(_, p)| !under(p))
}

impl Cmd {
    /// The entities and the parts it reads or edits in the scene, of those it
    /// names and those selected: nothing for a command of another kind.
    fn works_on(&mut self, doc: &crate::doc::Doc) -> Vec<Path> {
        match self {
            Cmd::DeleteSelection
            | Cmd::DuplicateSelection
            | Cmd::DuplicateInPlace
            | Cmd::CopySelection
            | Cmd::SelectChildren
            | Cmd::Align(..)
            | Cmd::Distribute(_)
            | Cmd::ArrayCopies { .. }
            | Cmd::DropToSurface
            | Cmd::PasteEntities(_)
            | Cmd::CreateEmpty(_)
            | Cmd::MoveToView
            | Cmd::AlignWithView
            | Cmd::AlignViewToSelected => doc.selection(),
            Cmd::Create { .. }
            | Cmd::Delete(_)
            | Cmd::Duplicate(_)
            | Cmd::Reparent { .. }
            | Cmd::Move { .. }
            | Cmd::Focus(_)
            | Cmd::Copy(_)
            | Cmd::MakePrefab(..)
            | Cmd::Unpack(_)
            | Cmd::AddAssetUnder(..)
            | Cmd::PutMaterial(..)
            | Cmd::NewMaterial(..)
            | Cmd::DropRipple(_) => {
                let mut paths = Vec::new();
                self.each_path(&mut |p| paths.push(p.clone()));
                paths
            }
            _ => Vec::new(),
        }
    }

    /// Every path of an entity in it.
    pub fn each_path(&mut self, f: &mut dyn FnMut(&mut Path)) {
        match self {
            Cmd::Select(p) | Cmd::LookThrough(p) | Cmd::NewMaterial(_, _, p) => {
                p.iter_mut().for_each(f)
            }
            Cmd::Create { parent: p, .. } => p.iter_mut().for_each(f),
            Cmd::Delete(p)
            | Cmd::Duplicate(p)
            | Cmd::MakePrefab(p, _)
            | Cmd::Unpack(p)
            | Cmd::Focus(p)
            | Cmd::Copy(p)
            | Cmd::AddAssetUnder(_, p)
            | Cmd::DropRipple(p)
            | Cmd::ToggleSelect(p)
            | Cmd::ApplyOverrides(p)
            | Cmd::ApplyChange(p, _)
            | Cmd::RevertChange(p, _)
            | Cmd::PutBack { instance: p, .. } => f(p),
            Cmd::PutMaterial(target, _) => f(&mut target.path),
            Cmd::SelectMany(all) | Cmd::RevertOverrides(all) => all.iter_mut().for_each(f),
            Cmd::Reparent { from, to } => {
                f(from);
                to.iter_mut().for_each(f);
            }
            Cmd::Move { paths, to, at } => {
                paths.iter_mut().for_each(&mut *f);
                // (Before which child: a step of a path like the others.)
                let mut place = [to.as_deref().unwrap_or(&[]), &[*at]].concat();
                if *at != usize::MAX {
                    f(&mut place);
                    *at = place[place.len() - 1];
                }
                to.iter_mut().for_each(f);
            }
            Cmd::Open(dialog) => dialog.each_path(f),
            _ => {}
        }
    }
}

impl App {
    fn parts_key(&self) -> Key {
        (self.doc.id(), self.doc.rev(), self.lib.rev())
    }

    /// The tree the instance at `path` shows. `None` for no instance, or one
    /// whose prefab is not there.
    pub fn part_tree(&mut self, path: &[usize]) -> Option<&Entity> {
        let key = self.parts_key();
        let (of, trees) = &mut self.parts.trees;
        if *of != key {
            *of = key;
            trees.clear();
        }
        if !trees.contains_key(path) {
            let instance = self.doc.scene.get(path).and_then(|e| e.prefab.as_ref());
            let tree = instance.and_then(|i| Some(self.lib.expand(i).ok()?.0));
            trees.insert(path.to_vec(), tree);
        }
        trees[path].as_ref()
    }

    /// Whose the part at `path` is, and its name. `None` when it is not there.
    pub fn part(&mut self, path: &[usize]) -> Option<(Whose, String)> {
        let (instance, at) = split(path)?;
        let tree = self.part_tree(instance)?;
        let name = below(tree, at)?.name.clone();
        let tree = self.parts.trees.1.get(instance)?.as_ref()?;
        let says = self.doc.scene.get(instance)?.prefab.as_ref()?;
        Some((whose(&self.lib, says, tree, at)?, name))
    }

    /// The name of the entity, or of the part, at `path`.
    pub fn name_at(&mut self, path: &[usize]) -> Option<String> {
        match split(path) {
            Some(_) => self.part(path).map(|(_, name)| name),
            None => self.doc.scene.get(path).map(|e| e.name.clone()),
        }
    }

    /// Its row in the Hierarchy becomes a field for its name.
    pub fn start_rename(&mut self, path: &[usize]) {
        if let Err(why) = self.only_in_prefab(path, "rename it") {
            self.log.toast(Level::Error, why);
        } else if let Some(name) = self.name_at(path) {
            self.renaming = Some((path.to_vec(), name));
        }
    }

    /// Is the entity at `path` one an instance can say nothing of, being a
    /// part of its prefab? In words, with what to do.
    pub fn only_in_prefab(&mut self, path: &[usize], what: &str) -> Result<(), String> {
        let Some((instance, _)) = split(path) else {
            return Ok(());
        };
        let of = self.doc.scene.get(instance).and_then(|e| e.prefab.as_ref());
        let of = of.map(|i| i.path.clone()).unwrap_or_default();
        match self.part(path) {
            Some((Whose::Added, _)) => Ok(()),
            Some((_, name)) => Err(format!(
                "`{name}` is a part of `{of}`: {what} in the prefab, or unpack the instance"
            )),
            None => Err("the part is not there any more".into()),
        }
    }

    /// The parts selected go on being the same ones, by their names, after the
    /// scene or a prefab changed; one that is gone leaves its instance
    /// selected. Once a frame, before anything is shown.
    pub fn settle_parts(&mut self) {
        let key = self.parts_key();
        let selection = self.doc.selection();
        if !selection.iter().any(|p| split(p).is_some()) {
            self.parts.known.1.clear();
            return;
        }
        let (of, known) = std::mem::take(&mut self.parts.known);
        let mut now = HashMap::new();
        let mut kept: Vec<Path> = Vec::new();
        for path in &selection {
            let mut path = path.clone();
            if let Some((instance, at)) = split(&path) {
                let was = known.get(&path).filter(|_| of != key);
                let tree = self.part_tree(instance);
                let at = tree.and_then(|tree| {
                    let at = match was {
                        Some(names) => find(tree, names)?,
                        None => at.to_vec(),
                    };
                    Some((names(tree, &at)?, at))
                });
                path = match at {
                    Some((names, at)) => {
                        let path = [instance, &[PARTS], &at].concat();
                        now.insert(path.clone(), names);
                        path
                    }
                    None => instance.to_vec(),
                };
            }
            if !kept.contains(&path)
                && self
                    .doc
                    .scene
                    .get(split(&path).map_or(&path[..], |s| s.0))
                    .is_some()
            {
                kept.push(path);
            }
        }
        if kept != selection {
            self.doc.select_many(kept);
        }
        self.parts.known = (key, now);
    }

    /// What is kept as the path of an entity and is read while instances are
    /// open.
    fn each_path(&mut self, f: &mut dyn FnMut(&mut Path)) {
        self.doc.selected.iter_mut().for_each(&mut *f);
        self.doc.extra.iter_mut().for_each(&mut *f);
        self.lod_preview.iter_mut().for_each(|(p, _)| f(p));
        self.renaming.iter_mut().for_each(|(p, _)| f(p));
        self.scene_view.each_path(f);
        for cmd in &mut self.cmds[self.parts.cmds..] {
            cmd.each_path(f);
        }
    }

    /// Unpack in the scene the instances with one of the parts `of` in them,
    /// until [`close_parts`](Self::close_parts). Whether there is any: with
    /// none nothing is done and there is nothing to close. `marked`: what
    /// comes may move, add or take out entities.
    pub fn open_parts(&mut self, of: &[Path], marked: bool) -> bool {
        if self.doc.scene.is_open() {
            return false;
        }
        let of = top_level(of);
        let mut at: Vec<Path> = of
            .iter()
            .filter_map(|p| Some(split(p)?.0.to_vec()))
            .collect();
        at.sort();
        at.dedup();
        if at.is_empty() {
            return false;
        }
        // What is made of the closed scene, made while it is.
        let _ = self.census();
        if self.kept.content() != self.content() {
            self.resolve_now();
        }
        let (key, content, refs) = (self.parts_key(), self.content(), self.doc.refs());
        let parts = &mut self.parts;
        let (scene, _) = self.doc.scene.unnoted(true);
        if parts.key == key && parts.slots.iter().map(|s| &s.at).eq(&at) {
            for slot in &mut parts.slots {
                slot.put_in(scene);
            }
        } else {
            parts.forget();
            for (n, path) in at.iter().enumerate() {
                let open_at = to_open(path, &at[..n]);
                parts.unpacked += 1;
                match open(scene, &self.lib, refs, &open_at) {
                    Ok((opened, says)) => parts.slots.push(Slot {
                        at: path.clone(),
                        open_at,
                        opened,
                        tree: None,
                        says: Some(says),
                    }),
                    Err(why) => {
                        for slot in parts.slots.iter_mut().rev() {
                            slot.put_away(scene);
                        }
                        parts.forget();
                        self.doc.scene.unnoted(false);
                        self.log.toast(Level::Error, why);
                        return false;
                    }
                }
            }
            parts.key = key;
        }
        if parts.labels_of != Some(content) {
            parts.labels_of = Some(content);
            let label = |(_, path): (usize, &Path)| {
                let range = self.resolved.under(path);
                let labels = labels(scene.get(path)?, &self.lib, path, range.len())?;
                Some((range, labels))
            };
            let all: Vec<_> = outermost(&at).filter_map(label).collect();
            parts.labels = [all.clone(), all];
        }
        if marked {
            for (n, slot) in parts.slots.iter().enumerate() {
                if let Some(e) = scene.get_mut(&slot.open_at) {
                    e.tags.push(mark(n));
                }
            }
        }
        parts.marked = marked;
        parts.in_game = self.game_is_pc && !self.game_behind;
        let game = parts.in_game.then_some(&mut self.resolved_game);
        parts.swap(&mut self.resolved, game);
        parts.before = (self.doc.selected.clone(), self.doc.extra.clone());
        parts.cmds = self.cmds.len();
        self.each_path(&mut |p| *p = to_open(p, &at));
        true
    }

    /// Pack the instances again. What was done to their parts is what they
    /// change in their prefabs; when one of them can not have it, everything
    /// done since they were opened is taken back, and why comes back.
    pub fn close_parts(&mut self) -> Result<(), String> {
        let parts = &mut self.parts;
        let game = parts.in_game.then_some(&mut self.resolved_game);
        parts.swap(&mut self.resolved, game);
        let (scene, touched) = self.doc.scene.unnoted(true);
        let mut open: Vec<Path> = parts.slots.iter().map(|s| s.open_at.clone()).collect();
        let edited = open.iter().any(|p| touched.reach(p));
        let mut why = None;
        if parts.marked {
            for (n, path) in open.iter_mut().enumerate() {
                if touched.above(path) {
                    let mut now = Vec::new();
                    match find_mark(&scene.entities, &mark(n), &mut now) {
                        true => *path = now,
                        false => why = Some("the instance is gone".to_string()),
                    }
                }
            }
            for path in open.iter().filter(|_| why.is_none()) {
                scene.get_mut(path).map(|e| e.tags.pop());
            }
        }
        if !edited {
            for slot in parts.slots.iter_mut().rev() {
                slot.put_away(scene);
            }
            self.doc.scene.unnoted(false);
            self.each_path(&mut |p| *p = to_closed(p, &open));
            return Ok(());
        }
        // The parts somebody keeps the path of, by name: they may be somewhere
        // else among the others when they come out of the prefab again.
        let mut named: HashMap<Path, (usize, Names)> = HashMap::new();
        self.each_path(&mut |p| {
            named.entry(p.clone()).or_default();
        });
        let (scene, _) = self.doc.scene.unnoted(true);
        named.retain(|path, (n, to)| {
            let of = |o: &&Path| path.starts_with(o) && path.get(o.len()) == Some(&0);
            let Some(instance) = open.iter().find(of) else {
                return false;
            };
            *n = instance.len();
            let root = scene.get(&path[..*n + 1]);
            let names = root.and_then(|root| names(root, &path[*n + 1..]));
            names.map(|names| *to = names).is_some()
        });
        let refs = self.doc.refs();
        let (scene, touched) = self.doc.scene.unnoted(true);
        let mut notes = Vec::new();
        for (slot, path) in self.parts.slots.iter_mut().zip(&open).rev() {
            if why.is_some() {
                break;
            }
            slot.opened.path = path.clone();
            match close(scene, &self.lib, refs, &slot.opened) {
                Ok(edited) => notes.extend(edited.notes),
                Err(e) => why = Some(e),
            }
        }
        if let Some(why) = why {
            let mut places = Places::default();
            let at: Vec<Path> = self.parts.slots.iter().map(|s| s.at.clone()).collect();
            outermost(&at).for_each(|(_, p)| places.gather(p));
            self.doc.scene.unnoted(false);
            self.doc.take_back(&places);
            let was: Vec<Path> = self.parts.slots.iter().map(|s| s.open_at.clone()).collect();
            self.each_path(&mut |p| *p = to_closed(p, &was));
            (self.doc.selected, self.doc.extra) = std::mem::take(&mut self.parts.before);
            self.parts.forget();
            return Err(why);
        }
        outermost(&open).for_each(|(_, p)| touched.gather(p));
        self.doc.scene.unnoted(false);
        self.parts.forget();
        self.doc.sync();
        let mut trees: HashMap<Path, Option<Entity>> = HashMap::new();
        let mut to: HashMap<Path, Path> = HashMap::new();
        for (path, (n, names)) in &named {
            let instance = to_closed(&path[..*n], &open);
            let tree = trees.entry(instance.clone()).or_insert_with(|| {
                let says = self.doc.scene.get(&instance)?.prefab.as_ref()?;
                Some(self.lib.expand(says).ok()?.0)
            });
            let at = tree.as_ref().and_then(|tree| find(tree, names));
            let path_now = match at {
                Some(at) => [&instance[..], &[PARTS], &at].concat(),
                None => instance,
            };
            to.insert(path.clone(), path_now);
        }
        self.each_path(&mut |p| {
            *p = match to.get(p) {
                Some(to) => to.clone(),
                None => to_closed(p, &open),
            }
        });
        for note in notes {
            self.log.toast(Level::Warn, note);
        }
        Ok(())
    }

    /// Change the entity, or the part, at `path`.
    pub fn edit_at(&mut self, path: &[usize], edit: impl FnOnce(&mut Entity)) {
        let mut at = path.to_vec();
        let open = self.open_parts(std::slice::from_ref(&at), false);
        if open {
            at = to_open(path, &[split(path).map_or(vec![], |s| s.0.to_vec())]);
        }
        if let Some(mut e) = self.doc.scene.own(&at) {
            edit(&mut e);
        }
        if open && let Err(why) = self.close_parts() {
            self.log.toast(Level::Error, why);
        }
    }

    /// Show `panel` with the instances of the selected parts open. An edit
    /// they can not have is said once, however many frames it goes on for.
    pub fn with_parts(&mut self, frame: u64, panel: impl FnOnce(&mut App)) {
        self.parts.shown = self.doc.selected.clone().and_then(|path| {
            let (instance, _) = split(&path)?;
            let (whose, _) = self.part(&path)?;
            let e = self.doc.scene.get(instance)?;
            Some(Shown {
                instance: instance.to_vec(),
                name: e.name.clone(),
                says: e.prefab.clone()?,
                whose,
            })
        });
        let open = self.open_parts(&self.doc.selection(), false);
        if open && let Some(shown) = &mut self.parts.shown {
            let at: Vec<Path> = self.parts.slots.iter().map(|s| s.at.clone()).collect();
            shown.instance = to_open(&shown.instance, &at);
        }
        panel(self);
        if !open {
            return;
        }
        if let Err(why) = self.close_parts() {
            let again = |(was, _, at): &(String, Key, u64)| *was == why && frame <= at + 2;
            if !self.parts.refused.as_ref().is_some_and(again) {
                self.log.toast(Level::Error, why.clone());
            }
            self.parts.refused = Some((why, self.parts_key(), frame));
        }
    }

    /// Why the last edit of a part was refused, until something changes.
    pub fn part_refused(&self) -> Option<&str> {
        let of_now = |r: &&(String, Key, u64)| r.1 == self.parts_key();
        self.parts.refused.as_ref().filter(of_now).map(|r| &*r.0)
    }

    /// [`run_one`](Self::run_one), with the instances whose parts `cmd` works
    /// on open.
    pub(crate) fn run(&mut self, mut cmd: Cmd, ctx: &eframe::egui::Context) -> Result<(), String> {
        match &cmd {
            Cmd::MakePrefab(p, _) => self.only_in_prefab(p, "make one of it")?,
            Cmd::Unpack(p) => self.only_in_prefab(p, "unpack it")?,
            _ => {}
        }
        let of = cmd.works_on(&self.doc);
        if !self.open_parts(&of, true) {
            return self.run_one(cmd, ctx);
        }
        let at: Vec<Path> = self.parts.slots.iter().map(|s| s.at.clone()).collect();
        cmd.each_path(&mut |p| *p = to_open(p, &at));
        let done = self.run_one(cmd, ctx);
        self.close_parts()?;
        done
    }
}
