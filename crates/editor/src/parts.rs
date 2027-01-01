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
use crate::carried::CameraAt;
use crate::changes::Places;
use crate::log::Level;
use crate::selection::Selection;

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

/// The names down to the parts selected in a document, as of a content.
type Known = (Key, HashMap<Path, Names>);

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
    /// One that no name reaches, the second of two of a name or under it, has
    /// a NUL first, which no override's target holds.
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
    let mut namesake = false;
    for i in path {
        let under = target.trim_matches('/');
        let of = |o: &&trino_scene::Override| !namesake && o.target.trim_matches('/') == under;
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
        // (A name finds the first of it: no override says anything of the next.)
        let nth = at.children[..*i].iter().filter(|c| c.name == e.name);
        let nth = nth.count();
        let mut same = theirs.children.iter().filter(|c| c.name == e.name);
        let first = same.next()?;
        theirs = match nth {
            0 => first,
            nth => same.nth(nth - 1).unwrap_or(first),
        };
        namesake |= nth > 0;
        if !target.is_empty() {
            target.push('/');
        }
        target.push_str(&e.name);
        at = e;
    }
    if namesake {
        target.insert(0, '\0');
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
    before: Selection,
    /// A selection by its revision, the instances open for it and what it is
    /// then: the next frame has the same, however many are selected.
    selections: Option<(u64, Vec<Path>, Selection)>,
    /// The revision of the selection as it was opened.
    opened_as: u64,
    /// The content and the selection [`App::settle_parts`] has seen to.
    settled: Option<(Key, u64)>,
    /// The trees of the instances looked at, and the names down to the parts
    /// that are selected, as of a content.
    trees: (Key, HashMap<Path, Option<Entity>>),
    /// (Of each document: the same path is another part in the next one.)
    known: HashMap<u64, Known>,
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

    /// The names of the parts selected in document `doc` are of another time:
    /// an undo or a redo brought its own selection with the scene.
    pub fn forget_names(&mut self, doc: u64) {
        self.known.remove(&doc);
        self.settled = None;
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
    /// names and those selected: an instance with a part among them is opened
    /// for it. `None` for a command of another kind.
    fn works_on(&mut self, doc: &crate::doc::Doc) -> Option<Vec<Path>> {
        let active = || doc.sel.active().cloned().into_iter().collect::<Vec<_>>();
        Some(match self {
            // What is done to an entity is done to what is under it: with a
            // part and its instance selected these are of the instance.
            Cmd::DeleteSelection
            | Cmd::DuplicateSelection
            | Cmd::DuplicateInPlace
            | Cmd::CopySelection
            | Cmd::SelectChildren
            | Cmd::Align(..)
            | Cmd::Distribute(_)
            | Cmd::DropToSurface
            | Cmd::WrapInCell => top_level(&doc.selection()),
            // These are of the active one, whatever else is selected. (Create
            // Empty is not here: it asks for a `Create`, which opens its own.)
            Cmd::CopyValues(_)
            | Cmd::ArrayCopies { .. }
            | Cmd::PasteEntities(_)
            | Cmd::AlignWithView
            | Cmd::AlignViewToSelected => active(),
            // (Where the active one is says where the others go.)
            Cmd::MoveToView => [top_level(&doc.selection()), active()].concat(),
            // (The destination holds nothing that moves: a part under it goes
            // out of its instance, into it.)
            Cmd::Move { paths, to, .. } => {
                let mut all = top_level(paths);
                all.extend(to.clone());
                all
            }
            // (These go to the root: nothing is over what moves.)
            Cmd::MoveInFile { paths, .. } | Cmd::MoveToFile(paths, _) => top_level(paths),
            Cmd::Reparent { from, to } => [Some(from.clone()), to.clone()]
                .into_iter()
                .flatten()
                .collect(),
            // (Many, and one may be under another: what an instance has
            // added is replaced with it.)
            Cmd::ReplaceWith { paths, .. } => top_level(paths),
            Cmd::Create { .. }
            | Cmd::Delete(_)
            | Cmd::Duplicate(_)
            | Cmd::Focus(_)
            | Cmd::Copy(_)
            | Cmd::MakePrefab(..)
            | Cmd::MakeVariant(crate::app::VariantOf::Instance(_), _)
            | Cmd::Unpack(_)
            | Cmd::AddAssetUnder(..)
            | Cmd::PutMaterial(..)
            | Cmd::NewMaterial(..)
            | Cmd::DropRipple(_) => {
                let mut paths = Vec::new();
                self.each_path(&mut |p| paths.push(p.clone()));
                paths
            }
            _ => return None,
        })
    }

    /// In a variant's document, whose one entity is no more than what the
    /// variant changes, what is asked of the entity is asked of its parts.
    fn of_variant(&mut self) {
        match self {
            // (On an instance it is about the part it names.)
            Cmd::PutMaterial(..)
            | Cmd::AddAssetUnder(crate::viewport::AssetPayload::Material(_), _) => {
                return;
            }
            Cmd::Create { parent, .. } if parent.is_none() => *parent = Some(vec![0]),
            Cmd::Move { to, at, .. } if to.as_deref() == Some(&[0]) => *at = usize::MAX,
            _ => {}
        }
        self.each_path(&mut |p| {
            if p[..] == [0] {
                p.push(PARTS);
            }
        });
    }

    /// Every path of an entity in it.
    pub fn each_path(&mut self, f: &mut dyn FnMut(&mut Path)) {
        match self {
            Cmd::Select(p) | Cmd::NewMaterial(_, _, p) => p.iter_mut().for_each(f),
            Cmd::LookThrough(camera) => camera.iter_mut().for_each(|(p, _)| f(p)),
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
            | Cmd::MakeVariant(crate::app::VariantOf::Instance(p), _)
            | Cmd::PutBack { instance: p, .. } => f(p),
            Cmd::PutMaterial(target, _) => f(&mut target.path),
            Cmd::SelectMany(all)
            | Cmd::RevertOverrides(all)
            | Cmd::ReplaceWith { paths: all, .. }
            // (The `at` among the roots is the same with instances open.)
            | Cmd::MoveInFile { paths: all, .. }
            | Cmd::MoveToFile(all, _) => all.iter_mut().for_each(f),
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
            return match self.doc.is_variant() {
                true => Err(format!(
                    "a variant is what it changes in its base: {what} there"
                )),
                false => Ok(()),
            };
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
        // (Nothing changed since: thousands may be selected.)
        if self.parts.settled == Some((key, self.doc.sel.rev())) {
            return;
        }
        if !self.doc.sel.iter().any(|p| split(p).is_some()) {
            self.parts.known.remove(&key.0);
            return;
        }
        let selection = self.doc.selection();
        let (of, known) = self.parts.known.remove(&key.0).unwrap_or_default();
        let mut now = HashMap::new();
        let mut kept: Vec<Path> = Vec::with_capacity(selection.len());
        for path in &selection {
            trino_scene::tally::visit();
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
            let entity = split(&path).map_or(&path[..], |s| s.0);
            if self.doc.scene.get(entity).is_some() {
                kept.push(path);
            }
        }
        // (A selection has each once: two parts gone leave their instance.)
        if kept != selection {
            self.doc.select_many(kept);
        }
        self.parts.known.insert(key.0, (key, now));
        self.parts.settled = Some((key, self.doc.sel.rev()));
    }

    /// What is kept as the path of an entity and is read while instances are
    /// open.
    fn each_path(&mut self, f: &mut dyn FnMut(&mut Path)) {
        self.map_selection(f);
        self.each_other_path(f);
    }

    /// [`each_path`](Self::each_path), but for the selection.
    fn each_other_path(&mut self, f: &mut dyn FnMut(&mut Path)) {
        self.lod_preview.iter_mut().for_each(|(p, _)| f(p));
        self.renaming.iter_mut().for_each(|(p, _)| f(p));
        self.scene_view.each_path(f);
        self.game_view.each_path(f);
        for cmd in &mut self.cmds[self.parts.cmds..] {
            cmd.each_path(f);
        }
    }

    fn map_selection(&mut self, f: &mut dyn FnMut(&mut Path)) {
        let mut active = self.doc.sel.active().cloned();
        let mut others = self.doc.sel.others().to_vec();
        active.iter_mut().for_each(&mut *f);
        others.iter_mut().for_each(f);
        self.doc.sel.set(active, others);
    }

    /// The selection of the closed scene is `was` again when it has its paths.
    fn same_selection(&mut self, was: &Selection) {
        if self.doc.sel.iter().eq(was.iter()) {
            self.doc.sel = was.clone();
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
        parts.cmds = self.cmds.len();
        match parts.selections.take() {
            // (Thousands may be selected: they are not gone through again.)
            Some((closed, of, open)) if closed == self.doc.sel.rev() && of == at => {
                parts.before = std::mem::replace(&mut self.doc.sel, open);
                self.each_other_path(&mut |p| *p = to_open(p, &at));
            }
            _ => {
                parts.before = self.doc.sel.clone();
                self.each_path(&mut |p| *p = to_open(p, &at));
            }
        }
        self.parts.opened_as = self.doc.sel.rev();
        true
    }

    /// Where the instances with their parts open are, in the closed scene:
    /// none while it is closed.
    pub fn open_instances(&self) -> Vec<Path> {
        let slots = self.parts.slots.iter().filter(|_| self.doc.scene.is_open());
        slots.map(|s| s.at.clone()).collect()
    }

    /// [`open_instances`](Self::open_instances), where they are in the scene
    /// as it is now.
    pub fn opened_at(&self) -> Vec<Path> {
        let slots = self.parts.slots.iter().filter(|_| self.doc.scene.is_open());
        slots.map(|s| s.open_at.clone()).collect()
    }

    /// The path the entity at `path` of the closed scene has as the scene is
    /// now: another one behind the parts of an instance that is open.
    pub fn as_open(&self, path: &[usize]) -> Path {
        to_open(path, &self.open_instances())
    }

    /// `paths` of the scene as it is now, with each part for its instance,
    /// once: what takes entities takes no part of one that is open.
    pub fn whole(&self, paths: Vec<Path>) -> Vec<Path> {
        if !self.doc.scene.is_open() {
            return paths;
        }
        // (An instance's parts are under its first child while it is open.)
        let of = |p: Path| {
            let slot = self.parts.slots.iter().find(|s| {
                let root = [&s.open_at[..], &[0]].concat();
                p.starts_with(&root)
            });
            slot.map_or(p, |s| s.open_at.clone())
        };
        let mut seen = std::collections::HashSet::new();
        let all = paths.into_iter().map(of);
        all.filter(|p| seen.insert(p.clone())).collect()
    }

    /// Pack the instances again. What was done to their parts is what they
    /// change in their prefabs; when one of them can not have it, everything
    /// done since they were opened is taken back, and why comes back.
    pub fn close_parts(&mut self) -> Result<(), String> {
        let parts = &mut self.parts;
        let game = parts.in_game.then_some(&mut self.resolved_game);
        parts.swap(&mut self.resolved, game);
        let variant = self.doc.is_variant();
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
        if variant && (scene.entities.len() != 1 || scene.entities[0].children.len() != 1) {
            why = Some("a variant has one root, its base's: put it under that".to_string());
        }
        if !edited && why.is_none() {
            for slot in parts.slots.iter_mut().rev() {
                slot.put_away(scene);
            }
            self.doc.scene.unnoted(false);
            if self.doc.sel.rev() == self.parts.opened_as {
                // The same one still: it is put back as it was, and what it
                // is open is kept for the next frame.
                let at = self.parts.slots.iter().map(|s| s.at.clone()).collect();
                let before = std::mem::take(&mut self.parts.before);
                let as_open = std::mem::replace(&mut self.doc.sel, before);
                self.parts.selections = Some((self.doc.sel.rev(), at, as_open));
                self.each_other_path(&mut |p| *p = to_closed(p, &open));
            } else {
                self.each_path(&mut |p| *p = to_closed(p, &open));
                self.same_selection(&self.parts.before.clone());
            }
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
            self.doc.sel = self.parts.before.clone();
            self.parts.forget();
            return Err(why);
        }
        outermost(&open).for_each(|(_, p)| touched.gather(p));
        self.doc.scene.unnoted(false);
        self.parts.forget();
        self.doc.sync();
        let mut trees: HashMap<Path, Option<Entity>> = HashMap::new();
        let mut to: HashMap<Path, Path> = HashMap::new();
        // (A part renamed is looked for by its new name from now on.)
        let mut now = HashMap::new();
        for (path, (n, names)) in &named {
            let instance = to_closed(&path[..*n], &open);
            let tree = trees.entry(instance.clone()).or_insert_with(|| {
                let says = self.doc.scene.get(&instance)?.prefab.as_ref()?;
                Some(self.lib.expand(says).ok()?.0)
            });
            let at = tree.as_ref().and_then(|tree| find(tree, names));
            let path_now = match at {
                Some(at) => {
                    let at = [&instance[..], &[PARTS], &at].concat();
                    now.insert(at.clone(), names.clone());
                    at
                }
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
        self.same_selection(&self.parts.before.clone());
        let key = self.parts_key();
        self.parts.known.insert(key.0, (key, now));
        for note in notes {
            self.log.toast(Level::Warn, note);
        }
        Ok(())
    }

    /// Read the document with the instances of these paths open: `look` has
    /// them as they are then.
    pub fn look_with_parts<R>(
        &mut self,
        paths: &[Path],
        look: impl FnOnce(&App, &[Path]) -> Result<R, String>,
    ) -> Result<R, String> {
        if !self.open_parts(paths, false) {
            return look(self, paths);
        }
        let at: Vec<Path> = self.parts.slots.iter().map(|s| s.at.clone()).collect();
        let paths: Vec<Path> = paths.iter().map(|p| to_open(p, &at)).collect();
        let seen = look(self, &paths);
        self.close_parts()?;
        seen
    }

    /// Change the entity, or the part, at `path`.
    pub fn edit_at(&mut self, path: &[usize], edit: impl FnOnce(&mut Entity)) {
        let done = self.edit_open(path, |app, at| {
            if let Some(mut e) = app.doc.scene.own(at) {
                edit(&mut e);
            }
            Ok(())
        });
        if let Err(why) = done {
            self.log.toast(Level::Error, why);
        }
    }

    /// `edit` with the entity, or the part, at `path` there to be changed: a
    /// part's instance is open while it runs, and the path `edit` gets is the
    /// one there is then.
    pub(crate) fn edit_open(
        &mut self,
        path: &[usize],
        edit: impl FnOnce(&mut App, &[usize]) -> Result<(), String>,
    ) -> Result<(), String> {
        let root = self.doc.root();
        let path = match self.doc.is_root(path) {
            true => &root[..],
            false => path,
        };
        let mut at = path.to_vec();
        let open = self.open_parts(std::slice::from_ref(&at), false);
        if open {
            at = to_open(path, &[split(path).map_or(vec![], |s| s.0.to_vec())]);
        }
        let done = edit(self, &at);
        match open {
            true => self.close_parts().and(done),
            false => done,
        }
    }

    /// Show `panel` with the instances of the selected parts open. An edit
    /// they can not have is said once, however many frames it goes on for.
    /// `whole`: a variant selected as such is there by its parts, which are
    /// all there is of it to move.
    pub fn with_parts(&mut self, frame: u64, whole: bool, panel: impl FnOnce(&mut App)) {
        let whole = whole
            && self.doc.is_variant()
            && self.doc.sel.active().is_some_and(|p| p[..] == [0])
            && self.part_tree(&[0]).is_some();
        if !whole {
            return self.show_with_parts(frame, panel);
        }
        let (was, root) = (self.doc.sel.clone(), self.doc.root());
        self.doc.sel.set(Some(root.clone()), was.others().to_vec());
        self.show_with_parts(frame, panel);
        if self.doc.sel.active() == Some(&root) {
            let others = self.doc.sel.others().to_vec();
            self.doc.sel.set(Some(vec![0]), others);
            self.same_selection(&was);
        }
    }

    fn show_with_parts(&mut self, frame: u64, panel: impl FnOnce(&mut App)) {
        self.parts.shown = self.doc.sel.active().cloned().and_then(|path| {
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

    /// The camera of the scene that the camera `nth` of the part at `path` is.
    fn instance_camera(&mut self, path: &[usize], nth: usize) -> Result<CameraAt, String> {
        let open = self.open_parts(&[path.to_vec()], false);
        let item = split(path).and_then(|(instance, _)| {
            let at = to_open(path, &[instance.to_vec()]);
            let is = |i: &usize| {
                let item = &self.resolved.items[*i];
                item.owner == at && item.camera.is_some()
            };
            self.resolved.under(&at).filter(is).nth(nth)
        });
        if open {
            self.close_parts()?;
        }
        let item = item.ok_or("nothing to look through: the part has no such camera")?;
        Ok(crate::carried::camera_at(&self.resolved, item))
    }

    /// [`run_one`](Self::run_one), with the instances whose parts `cmd` works
    /// on open.
    pub(crate) fn run(&mut self, mut cmd: Cmd, ctx: &eframe::egui::Context) -> Result<(), String> {
        match &cmd {
            // (A part is no entity: its camera is one of its instance's.)
            Cmd::LookThrough(Some((part, nth))) if split(part).is_some() => {
                let camera = self.instance_camera(part, *nth)?;
                return self.run_one(Cmd::LookThrough(Some(camera)), ctx);
            }
            Cmd::ReplaceWith { paths, .. } => {
                for path in &top_level(paths) {
                    self.only_in_prefab(path, "replace it")?;
                }
            }
            Cmd::MakePrefab(p, _) => self.only_in_prefab(p, "make one of it")?,
            Cmd::MakeVariant(crate::app::VariantOf::Instance(p), _) => {
                self.only_in_prefab(p, "make one of it")?
            }
            Cmd::Unpack(p) if self.doc.is_variant() && p[..] == [0] => {
                return Err(
                    "a variant is what it changes in its base: it is not unpacked".to_string(),
                );
            }
            Cmd::Unpack(p) => self.only_in_prefab(p, "unpack it")?,
            _ => {}
        }
        let mut of = cmd.works_on(&self.doc).unwrap_or_default();
        if self.doc.is_variant() && cmd.works_on(&self.doc).is_some() {
            let root = self.doc.root();
            self.map_selection(&mut |p| {
                if p[..] == [0] {
                    p.clone_from(&root);
                }
            });
            cmd.of_variant();
            let by_name = matches!(
                cmd,
                Cmd::PutMaterial(..)
                    | Cmd::AddAssetUnder(crate::viewport::AssetPayload::Material(_), _)
            );
            of = if by_name {
                cmd.works_on(&self.doc).unwrap_or_default()
            } else {
                vec![root]
            };
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::{ModelComponent, Override, Prefab, resolve};

    fn with(name: &str, children: Vec<Entity>) -> Entity {
        let mut e = Entity::new(name).with_model(ModelComponent::new("models/crate"));
        e.children = children;
        e
    }

    /// `post(arm(lamp) arm base)`: two parts have one name.
    fn library() -> Library {
        let arm = with("arm", vec![with("lamp", vec![])]);
        let root = with("post", vec![arm, with("arm", vec![]), with("base", vec![])]);
        let mut lib = Library::default();
        lib.insert_prefab("prefabs/post", Prefab::new(root));
        lib
    }

    fn instance(name: &str, children: Vec<Entity>) -> Entity {
        let mut e = Entity::new(name);
        e.prefab = Some(PrefabInstance::new("prefabs/post"));
        e.children = children;
        e
    }

    /// `yard(one(cat(two)) dog)`: an instance under an instance's own child.
    fn scene() -> Scene {
        let mut s = Scene::new("s");
        let cat = with("cat", vec![instance("two", vec![])]);
        let yard = with(
            "yard",
            vec![instance("one", vec![cat]), with("dog", vec![])],
        );
        s.entities = vec![yard];
        s
    }

    #[test]
    fn a_path_says_the_instance_and_the_part() {
        assert_eq!(split(&[0, 3]), None);
        assert_eq!(split(&[0, 3, PARTS]), Some((&[0, 3][..], &[][..])));
        assert_eq!(split(&[0, PARTS, 2, 1]), Some((&[0][..], &[2, 1][..])));
    }

    /// Every path of a scene, and of its instances' parts, there and back,
    /// with one of them open, the other, and both, the one inside the other.
    #[test]
    fn a_path_is_the_same_entity_with_the_instances_open() {
        let (lib, closed) = (library(), scene());
        let (one, two): (&[usize], &[usize]) = (&[0, 0], &[0, 0, 0, 0]);
        for at in [vec![one], vec![two], vec![one, two]] {
            let at: Vec<Path> = at.into_iter().map(Path::from).collect();
            let mut s = closed.clone();
            let mut open_at = Vec::new();
            for (n, path) in at.iter().enumerate() {
                let to = to_open(path, &at[..n]);
                let (opened, _) = open(&mut s, &lib, Refs::Scene, &to).unwrap();
                assert_eq!(opened.at, 0);
                open_at.push(to);
            }
            let mut seen = 0;
            let mut check = |path: &[usize], name: &str| {
                let there = to_open(path, &at);
                assert_eq!(s.get(&there).unwrap().name, name, "{path:?}");
                assert_eq!(to_closed(&there, &open_at), path);
                seen += 1;
            };
            closed.walk(|path, e| check(path, &e.name));
            let tree = lib.prefabs["prefabs/post"].root.clone();
            for instance in &at {
                for (part, name) in [(&[][..], "post"), (&[0, 0], "lamp"), (&[2], "base")] {
                    assert_eq!(below(&tree, part).unwrap().name, name);
                    check(&[&instance[..], &[PARTS], part].concat(), name);
                }
            }
            assert_eq!(seen, 5 + 3 * at.len());
        }
    }

    #[test]
    fn a_part_is_found_by_its_names_wherever_it_goes() {
        let mut tree = library().prefabs["prefabs/post"].root.clone();
        let lamp = names(&tree, &[0, 0]).unwrap();
        let second = names(&tree, &[1]).unwrap();
        tree.children.insert(0, Entity::new("new"));
        assert_eq!(find(&tree, &lamp), Some(vec![1, 0]));
        assert_eq!(find(&tree, &second), Some(vec![2]));
        tree.children.remove(1);
        assert_eq!(find(&tree, &lamp), None);
        assert_eq!(names(&tree, &[7]), None);
    }

    #[test]
    fn a_part_is_the_prefabs_or_the_instances_own() {
        let lib = library();
        let mut inst = PrefabInstance::new("prefabs/post");
        inst.overrides = vec![
            Override {
                target: "base".into(),
                added: vec![with("cat", vec![with("tail", vec![])])],
                ..Default::default()
            },
            // (The parts after it have another place than in the prefab.)
            Override {
                target: "arm".into(),
                removed: true,
                ..Default::default()
            },
            Override {
                target: String::new(),
                added: vec![with("kite", vec![])],
                ..Default::default()
            },
        ];
        let (tree, _) = lib.expand(&inst).unwrap();
        let of = |path: &[usize]| whose(&lib, &inst, &tree, path);
        let base = tree.children.iter().position(|c| c.name == "base").unwrap();
        assert_eq!(of(&[]), Some(Whose::Prefab(String::new())));
        assert_eq!(of(&[base]), Some(Whose::Prefab("base".into())));
        assert_eq!(of(&[base, 0]), Some(Whose::Added));
        assert_eq!(of(&[base, 0, 0]), Some(Whose::Added));
        // (As many children as the prefab's root has, and the last is no part.)
        assert_eq!(tree.children.len(), 3);
        assert_eq!(of(&[2]), Some(Whose::Added));
        assert_eq!(of(&[9]), None);
        inst.path = "prefabs/none".into();
        assert_eq!(whose(&lib, &inst, &tree, &[]), None);
    }

    /// What the views say of whose an item is with the instance open is what
    /// the opened scene resolves to, and a click finds the same part.
    #[test]
    fn the_items_are_the_parts_the_opened_scene_has() {
        let (lib, closed) = (library(), scene());
        let mut s = closed.clone();
        let _ = open(&mut s, &lib, Refs::Scene, &[0, 0]).unwrap();
        let (was, now) = (resolve(&closed, &lib, 0.0), resolve(&s, &lib, 0.0));
        let range = was.under(&[0, 0]);
        assert_eq!(range, now.under(&[0, 0]));
        let said = labels(s.get(&[0, 0]).unwrap(), &lib, &[0, 0], range.len()).unwrap();
        let own = [vec![0, 0]];
        let mut parts = 0;
        for (n, (owner, from_prefab)) in range.clone().zip(&said) {
            let item = &now.items[n];
            assert_eq!(
                (owner, *from_prefab),
                (&item.owner, item.from_prefab),
                "{}",
                item.name
            );
            assert_eq!(item.name, was.items[n].name);
            let part = of_item(&closed, &lib, &was, n);
            if was.items[n].owner == [0, 0] && was.items[n].from_prefab {
                assert_eq!(part, Some(to_closed(owner, &own)), "{}", item.name);
                parts += 1;
            }
        }
        assert_eq!(parts, 5);
        assert!(labels(s.get(&[0, 0]).unwrap(), &lib, &[0, 0], 2).is_none());
    }

    /// In a prefab's own document a reference is from its root, in the parts
    /// of an instance in it too, and closes as it was.
    #[test]
    fn a_reference_of_a_prefabs_document_is_from_its_root() {
        let mut lib = library();
        let to = |name: &str| trino_scene::PropsComponent {
            kind: "link".into(),
            fields: vec![trino_scene::PropField {
                key: "to".into(),
                value: trino_scene::PropValue::Entity(name.into()),
            }],
            ..Default::default()
        };
        let mut post = lib.prefabs["prefabs/post"].clone();
        post.root.children[2].props = Some(to("./arm"));
        lib.insert_prefab("prefabs/post", post);
        let mut s = Scene::new("prefabs/yard");
        s.entities = scene().entities;
        let before = s.clone();
        let (opened, says) = open(&mut s, &lib, Refs::Prefab, &[0, 0]).unwrap();
        let base = s.get(&[0, 0, 0, 2]).unwrap();
        assert_eq!(base.props, Some(to("./one/post/arm")));
        assert_eq!(says, PrefabInstance::new("prefabs/post"));
        // The part refers to the dog of the prefab that is open.
        s.get_mut(&[0, 0, 0, 2]).unwrap().props = Some(to("./dog"));
        close(&mut s, &lib, Refs::Prefab, &opened).unwrap();
        let says = s.get(&[0, 0]).unwrap().prefab.clone().unwrap();
        assert_eq!(says.overrides.len(), 1);
        let (tree, stale) = lib.expand(&says).unwrap();
        assert!(stale.is_empty());
        let link = tree.children[2].props.clone().unwrap();
        assert_ne!(link, to("./arm"));
        // And back: it changes nothing.
        let (opened, _) = open(&mut s, &lib, Refs::Prefab, &[0, 0]).unwrap();
        assert_eq!(s.get(&[0, 0, 0, 2]).unwrap().props, Some(to("./dog")));
        s.get_mut(&[0, 0, 0, 2]).unwrap().props = Some(to("./one/post/arm"));
        close(&mut s, &lib, Refs::Prefab, &opened).unwrap();
        assert!(s == before);
    }

    #[test]
    fn only_what_is_under_nothing_else_is_done() {
        let all: Vec<Path> = vec![vec![1], vec![1, 2], vec![0, 3], vec![1, 2, 0]];
        let top: Vec<_> = outermost(&all).map(|(n, _)| n).collect();
        assert_eq!(top, [0, 2]);
    }
}
