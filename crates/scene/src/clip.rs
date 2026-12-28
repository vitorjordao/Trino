//! Entities taken from one place of a scene to another (issue #333, ADR 0110):
//! copied as text and pasted, duplicated, or moved under another parent at a
//! place among its children.
//!
//! What refers to an entity names it by its path (ADR 0053), and a copy has
//! another one. Among entities copied together a reference is to the copy; one
//! to anything else stays as it was written. So the text of a copy says, in a
//! comment on its first line, how references named what was copied:
//!
//! ```text
//! // trino copy from ["gameplay/exit"]
//! (name: "exit", ..)
//! ```
//!
//! One entity is written alone and several as a list. A text without the line,
//! written by hand or by another program, is read as if it came from the root
//! of a scene.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::resolve::name_matches;
use crate::{Entity, Scene, VisComponent};

/// What the first line of a copy starts with.
const HEAD: &str = "// trino copy from ";

/// How the references of a document name its entities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refs {
    /// By the path of names from the scene's root: `a/b`.
    Scene,
    /// From the prefab's root, the document's only one: `.` and `./b`.
    Prefab,
}

impl Refs {
    /// How a reference names the entity at `path`.
    pub fn name(self, scene: &Scene, path: &[usize]) -> Option<String> {
        let mut names = Vec::new();
        for i in 1..=path.len() {
            names.push(scene.get(&path[..i])?.name.as_str());
        }
        Some(match self {
            Refs::Scene => names.join("/"),
            Refs::Prefab => {
                names[0] = ".";
                names.join("/")
            }
        })
    }

    /// How it names `name` under what it names `parent` (`None`: a root).
    fn below(self, parent: Option<&str>, name: &str) -> String {
        match (self, parent) {
            (_, Some(p)) => format!("{p}/{name}"),
            (Refs::Scene, None) => name.into(),
            (Refs::Prefab, None) => ".".into(),
        }
    }
}

/// Entities copied together, each with what is under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub entities: Vec<Entity>,
    /// How a reference named each where it was copied.
    pub from: Vec<String>,
}

impl Clip {
    /// The entities at `paths` in the order of the tree; one under another is
    /// copied with it, once.
    pub fn of(scene: &Scene, paths: &[Vec<usize>], refs: Refs) -> Clip {
        let top = top_level(paths);
        let each = top
            .iter()
            .filter_map(|p| Some((scene.get(p)?.clone(), refs.name(scene, p)?)));
        let (entities, from) = each.unzip();
        Clip { entities, from }
    }

    pub fn to_ron(&self) -> String {
        let pretty = ron::ser::PrettyConfig::default();
        let from = ron::to_string(&self.from).expect("names are text");
        let body = match &self.entities[..] {
            [e] => ron::ser::to_string_pretty(e, pretty),
            all => ron::ser::to_string_pretty(all, pretty),
        };
        let body = body.expect("serialization cannot fail");
        format!("{HEAD}{from}\n{body}")
    }

    /// Read what [`to_ron`](Self::to_ron) writes, and what a person or a
    /// program would: an entity, a list of them, or several with commas and no
    /// brackets.
    pub fn from_ron(text: &str) -> Result<Clip, String> {
        let text = text.trim_start_matches('\u{feff}').trim();
        let head = text.lines().next().and_then(|l| l.strip_prefix(HEAD));
        let from: Option<Vec<String>> = head.and_then(|h| ron::from_str(h.trim()).ok());
        let one = ron::from_str::<Entity>(text).map(|e| vec![e]);
        let entities = one.or_else(|alone| {
            let list = ron::from_str::<Vec<Entity>>(text);
            let list = list.or_else(|_| ron::from_str::<Vec<Entity>>(&format!("[{text}\n]")));
            list.map_err(|_| alone.to_string())
        })?;
        if entities.is_empty() {
            return Err("an empty list".into());
        }
        let from = from.filter(|f| f.len() == entities.len());
        let from = from.unwrap_or_else(|| entities.iter().map(|e| e.name.clone()).collect());
        Ok(Clip { entities, from })
    }

    /// Put them under `parent` (`None`: at the root), before its child number
    /// `at`, or after the last. A name the scene has already gets a number, and
    /// references among them follow. Returns their paths; `None` with no
    /// parent there.
    pub fn paste(
        mut self,
        scene: &mut Scene,
        parent: Option<&[usize]>,
        at: usize,
        refs: Refs,
    ) -> Option<Vec<Vec<usize>>> {
        let above = match parent {
            Some(p) => Some(refs.name(scene, p)?),
            None => None,
        };
        let mut names = Names::of(scene);
        let mut to = Vec::with_capacity(self.entities.len());
        for e in &mut self.entities {
            e.name = names.unique(&e.name);
            to.push(refs.below(above.as_deref(), &e.name));
        }
        relink(&mut self.entities, &self.from, &to);
        put(scene, parent, at, self.entities)
    }
}

/// Names not to give again.
pub(crate) struct Names {
    taken: HashSet<String>,
    /// The last number tried for a name, so that a thousand copies of one do
    /// not each count from two.
    last: HashMap<String, usize>,
}

impl Names {
    pub fn of(scene: &Scene) -> Names {
        let mut taken = HashSet::new();
        scene.walk(|_, e| {
            taken.insert(e.name.clone());
        });
        let last = HashMap::new();
        Names { taken, last }
    }

    /// `base`, or `base-2`, `base-3`, .. when it is taken; taken from now on.
    pub fn unique(&mut self, base: &str) -> String {
        if self.taken.insert(base.into()) {
            return base.into();
        }
        let last = self.last.entry(base.into()).or_insert(1);
        loop {
            *last += 1;
            let name = format!("{base}-{last}");
            if self.taken.insert(name.clone()) {
                return name;
            }
        }
    }
}

/// Make the references `entities` hold follow a copy: one that names what
/// was at `from[i]`, or something under it, names the same at `to[i]`. Every
/// other reference stays. (`from` and `to` are the entities', in order.)
fn relink(entities: &mut [Entity], from: &[String], to: &[String]) {
    // (Of two entities with one path a reference means the first.)
    let mut moved: HashMap<&str, &str> = HashMap::new();
    for (from, to) in from.iter().zip(to) {
        moved.entry(from).or_insert(to);
    }
    let follow = |r: &mut String| {
        let mut end = r.len();
        while end > 0 {
            if let Some(to) = moved.get(&r[..end]) {
                *r = format!("{to}{}", &r[end..]);
                return;
            }
            end = r[..end].rfind('/').unwrap_or(0);
        }
    };
    let rooms = rooms(entities, from, to);
    each_mut(entities, &mut |e| {
        for p in e.blocks_mut() {
            for f in &mut p.fields {
                f.value.each_ref_mut("", &mut |_, r| follow(r));
            }
        }
        for o in e.prefab.iter_mut().flat_map(|i| &mut i.overrides) {
            let blocks = o.blocks.iter_mut().flat_map(|b| &mut b.fields);
            for f in o.props.iter_mut().chain(blocks) {
                f.value.each_ref_mut("", &mut |_, r| {
                    // (`./x` is of the instance it is in.)
                    if *r != "." && !r.starts_with("./") {
                        follow(r)
                    }
                });
            }
        }
        if let Some(VisComponent::Portal { a, b, .. }) = &mut e.vis {
            for name in [a, b] {
                let new = rooms.iter().find_map(|room| room.follow(name));
                *name = new.unwrap_or_else(|| std::mem::take(name));
            }
        }
    });
}

/// A copied cell, or an instance that may have cells: a portal names a cell by
/// the end of its path.
struct Room {
    from: String,
    to: String,
    instance: bool,
}

impl Room {
    fn follow(&self, name: &str) -> Option<String> {
        if !self.instance {
            return name_matches(&self.from, name).then(|| self.to.clone());
        }
        let cuts = name.match_indices('/').map(|(i, _)| i);
        let cut = cuts.rev().find(|i| name_matches(&self.from, &name[..*i]))?;
        Some(format!("{}{}", self.to, &name[cut..]))
    }
}

fn rooms(entities: &[Entity], from: &[String], to: &[String]) -> Vec<Room> {
    // (A cell's path is of names alone.)
    let plain = |r: &str, name: &str| match r.strip_prefix("./") {
        Some(below) => below.to_string(),
        None if r == "." => name.to_string(),
        None => r.to_string(),
    };
    fn add(e: &Entity, from: String, to: String, out: &mut Vec<Room>) {
        for c in &e.children {
            let below = |p: &str| format!("{p}/{}", c.name);
            add(c, below(&from), below(&to), out);
        }
        let instance = e.prefab.is_some();
        if instance || matches!(e.vis, Some(VisComponent::Cell { .. })) {
            out.push(Room { from, to, instance });
        }
    }
    let mut out = Vec::new();
    let mut portals = false;
    walk(entities, &mut |e| {
        portals |= matches!(e.vis, Some(VisComponent::Portal { .. }));
    });
    if portals {
        for ((e, from), to) in entities.iter().zip(from).zip(to) {
            add(e, plain(from, &e.name), plain(to, &e.name), &mut out);
        }
    }
    out
}

fn walk(list: &[Entity], f: &mut dyn FnMut(&Entity)) {
    for e in list {
        f(e);
        walk(&e.children, f);
    }
}

fn each_mut(list: &mut [Entity], f: &mut dyn FnMut(&mut Entity)) {
    for e in list {
        f(e);
        each_mut(&mut e.children, f);
    }
}

/// `paths` in the order of the tree, without those under another of them:
/// what is done to an entity is done to what is under it.
pub fn top_level(paths: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut sorted: Vec<&Vec<usize>> = paths.iter().filter(|p| !p.is_empty()).collect();
    sorted.sort();
    let mut top: Vec<Vec<usize>> = Vec::new();
    for p in sorted {
        // (Sorted, what is under an entity comes right after it.)
        if !top.last().is_some_and(|t| p.starts_with(t)) {
            top.push(p.clone());
        }
    }
    top
}

/// Which children of which parents some entities are ([`top_level`] made the
/// list).
struct Picked(BTreeMap<Vec<usize>, Vec<usize>>);

impl Picked {
    fn of(top: &[Vec<usize>]) -> Picked {
        let mut of: BTreeMap<Vec<usize>, Vec<usize>> = BTreeMap::new();
        for p in top {
            let (at, parent) = p.split_last().expect("a path of an entity");
            of.entry(parent.to_vec()).or_default().push(*at);
        }
        Picked(of)
    }

    /// How many of them are children of `parent` before its number `at`.
    fn before(&self, parent: &[usize], at: usize) -> usize {
        let of = self.0.get(parent);
        of.map_or(0, |of| of.partition_point(|i| *i < at))
    }

    /// Each list of children that has any of them, with which they are. The
    /// last parents come first: what changes in one list does not move those
    /// still to come.
    fn each_list(
        &self,
        scene: &mut Scene,
        mut f: impl FnMut(&[usize], &[usize], &mut Vec<Entity>),
    ) {
        for (parent, which) in self.0.iter().rev() {
            if let Some(list) = children(scene, parent) {
                f(parent, which, list);
            }
        }
    }
}

fn children<'a>(scene: &'a mut Scene, parent: &[usize]) -> Option<&'a mut Vec<Entity>> {
    match parent {
        [] => Some(&mut scene.entities),
        p => Some(&mut scene.get_mut(p)?.children),
    }
}

/// Put `entities` before child number `at` of `parent`, or after the last.
fn put(
    scene: &mut Scene,
    parent: Option<&[usize]>,
    at: usize,
    entities: Vec<Entity>,
) -> Option<Vec<Vec<usize>>> {
    let parent = parent.unwrap_or(&[]);
    let list = children(scene, parent)?;
    let at = at.min(list.len());
    let paths = (at..at + entities.len()).map(|i| [parent, &[i]].concat());
    let paths = paths.collect();
    list.splice(at..at, entities);
    Some(paths)
}

impl Scene {
    /// Take out the entities at `paths`, each with what is under it, in the
    /// order of the tree.
    pub fn take(&mut self, paths: &[Vec<usize>]) -> Vec<Entity> {
        let mut taken: Vec<(Vec<usize>, Entity)> = Vec::new();
        Picked::of(&top_level(paths)).each_list(self, |parent, which, list| {
            let mut which = which.iter().peekable();
            let mut kept = Vec::with_capacity(list.len());
            for (i, e) in std::mem::take(list).into_iter().enumerate() {
                match which.next_if_eq(&&i) {
                    Some(_) => taken.push(([parent, &[i]].concat(), e)),
                    None => kept.push(e),
                }
            }
            *list = kept;
        });
        taken.sort_by(|a, b| a.0.cmp(&b.0));
        taken.into_iter().map(|(_, e)| e).collect()
    }

    /// Move the entities at `paths` under `parent` (`None`: to the root),
    /// before its child number `at` as they are now, or after the last; they
    /// keep the order they have in the tree. Returns where they are; `None`,
    /// and nothing moves, with no parent there or one that is among them.
    pub fn move_to(
        &mut self,
        paths: &[Vec<usize>],
        parent: Option<&[usize]>,
        at: usize,
    ) -> Option<Vec<Vec<usize>>> {
        let top = top_level(paths);
        let mut parent = parent.unwrap_or(&[]).to_vec();
        if top.iter().any(|p| parent.starts_with(p)) {
            return None;
        }
        children(self, &parent)?;
        // Where both are once those before them are gone.
        let picked = Picked::of(&top);
        let at = at - picked.before(&parent, at);
        let was = parent.clone();
        for d in 0..was.len() {
            parent[d] -= picked.before(&was[..d], was[d]);
        }
        let entities = self.take(&top);
        put(self, Some(&parent), at, entities)
    }

    /// Copy the entities at `paths`, each copy right after its own; `change`
    /// is told of every one. References among them are to the copies, as when
    /// they are pasted. Returns where the copies are.
    pub fn duplicate(
        &mut self,
        paths: &[Vec<usize>],
        refs: Refs,
        mut change: impl FnMut(&mut Entity),
    ) -> Vec<Vec<usize>> {
        let mut top = top_level(paths);
        top.retain(|p| self.get(p).is_some());
        let Clip { mut entities, from } = Clip::of(self, &top, refs);
        let mut names = Names::of(self);
        let mut to = Vec::with_capacity(from.len());
        for (e, from) in entities.iter_mut().zip(&from) {
            e.name = names.unique(&e.name);
            let above = from.rsplit_once('/').map(|(above, _)| above);
            to.push(refs.below(above, &e.name));
            change(e);
        }
        relink(&mut entities, &from, &to);
        let picked = Picked::of(&top);
        let mut copies: HashMap<&[usize], Entity> =
            top.iter().map(Vec::as_slice).zip(entities).collect();
        picked.each_list(self, |parent, which, list| {
            let copy = |at: &usize| (*at, copies.remove(&[parent, &[*at]].concat()[..]));
            let mut mine = which.iter().map(copy).peekable();
            let mut all = Vec::with_capacity(list.len() + which.len());
            for (i, e) in std::mem::take(list).into_iter().enumerate() {
                all.push(e);
                all.extend(mine.next_if(|(at, _)| *at == i).and_then(|(_, copy)| copy));
            }
            *list = all;
        });
        // A copy is after its own, and all are after the copies before them.
        let moved = |p: &Vec<usize>| {
            let at = |d: usize| p[d] + picked.before(&p[..d], p[d]);
            let mut path: Vec<usize> = (0..p.len()).map(at).collect();
            *path.last_mut().expect("a path of an entity") += 1;
            path
        };
        top.iter().map(moved).collect()
    }
}
