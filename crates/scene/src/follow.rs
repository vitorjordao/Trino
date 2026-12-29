//! References that follow a rename or a move (issue #357, ADR 0112).
//!
//! What refers to an entity names it by its path (ADR 0053), so renaming it,
//! or moving it under another parent, gives it and all under it other names.
//! [`plan`] is asked **before** such an edit: it says which references of the
//! document change and to what, or why the edit would leave one meaning
//! another entity than it does.
//!
//! - A reference follows what it named before the edit: an entity, or a part of
//!   an instance, one that is hidden too. One that named nothing, or two
//!   entities, stays as it was written.
//! - An edit after which a reference could only name two entities is a
//!   [`Clash`]: nothing is to be changed then.
//! - A portal names a cell by the end of its path and means the first that ends
//!   so. It goes on meaning the same cell, by a longer end where it must.
//!
//! Only the document given is looked at. What another file says of it is for
//! [`still_names`] and [`still_names_part`].

use std::collections::{HashMap, HashSet};

use crate::changes::{absolute, relative, target_path};
use crate::clip::{Refs, Room, has_portals, top_level};
use crate::prefab::Around;
use crate::resolve::name_matches;
use crate::{Entity, Library, PrefabInstance, Scene, VisComponent};

/// The step of a path into the parts of an instance.
const PARTS: usize = usize::MAX;

/// An edit that gives entities other paths.
#[derive(Clone, Copy, Debug)]
pub enum Reshape<'a> {
    /// The entity at `path` gets `name`.
    Rename { path: &'a [usize], name: &'a str },
    /// [`Scene::move_to`] with the same arguments.
    Move {
        paths: &'a [Vec<usize>],
        parent: Option<&'a [usize]>,
        at: usize,
    },
}

/// What an edit changes of the references of a document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Follow {
    /// The entities that hold one that changes.
    writes: Vec<Write>,
    /// The name paths that are others after the edit: before and after. What
    /// is under them follows.
    pub moved: Vec<(String, String)>,
}

/// What one entity's references change to.
#[derive(Clone, Debug, PartialEq)]
struct Write {
    /// Its place before the edit.
    at: Vec<usize>,
    /// Which of its references ([`own_refs`]) get what, in order.
    new: Vec<(usize, String)>,
}

impl Follow {
    /// How many references change.
    pub fn count(&self) -> usize {
        self.writes.iter().map(|w| w.new.len()).sum()
    }

    /// The paths of the entities that hold one.
    pub fn holders(&self) -> impl Iterator<Item = &[usize]> {
        self.writes.iter().map(|w| &w.at[..])
    }

    /// Write what changes in `e`, the entity of [`holders`](Self::holders)
    /// number `i`. What is under it is not looked at.
    pub fn write(&self, i: usize, e: &mut Entity) {
        let Some(of) = self.writes.get(i) else {
            return;
        };
        let (mut new, mut nth) = (of.new.iter().peekable(), 0);
        own_refs_mut(e, &mut |r| {
            if let Some((_, to)) = new.next_if(|(at, _)| *at == nth) {
                r.clone_from(to);
            }
            nth += 1;
        });
    }

    /// Write all of it, before the edit is done.
    pub fn apply(&self, scene: &mut Scene) {
        for (i, w) in self.writes.iter().enumerate() {
            if let Some(e) = scene.get_mut(&w.at) {
                self.write(i, e);
            }
        }
    }
}

/// Why an edit can not be done: a reference would mean something else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clash {
    /// `name` would be the path of two entities, and `holder` refers to one.
    Two { name: String, holder: String },
    /// No name would say the cell `cell` that a portal of `holder` means.
    Cell { cell: String, holder: String },
    /// What `holder` refers to would have no name.
    Unnamed { holder: String },
}

impl std::fmt::Display for Clash {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Clash::Two { name, holder } => write!(
                f,
                "`{name}` would be two entities, and `{holder}` refers to it: give one of them \
                 another name first"
            ),
            Clash::Cell { cell, holder } => write!(
                f,
                "the portal `{holder}` means the cell `{cell}`, and after this no name would say \
                 it: give the cells different names first"
            ),
            Clash::Unnamed { holder } => write!(
                f,
                "`{holder}` refers to it, and it would have no name: give it one"
            ),
        }
    }
}

/// An entity that goes, with what is under it.
struct Top {
    path: Vec<usize>,
    old: String,
    new: String,
    /// Where it goes among the others ([`order`]).
    order: Vec<(usize, usize)>,
    /// Is all above it visible, where it is and where it goes?
    shown: [bool; 2],
}

/// Its place in the order of the tree, comparable with one that something is
/// put into: between the children `at - 1` and `at` is `(2 * at, k)`.
fn order(path: &[usize]) -> Vec<(usize, usize)> {
    path.iter()
        .map(|&i| (i.saturating_mul(2).saturating_add(1), 0))
        .collect()
}

fn joined(above: &str, name: &str) -> String {
    match above {
        "" => name.into(),
        above => format!("{above}/{name}"),
    }
}

/// Is all of `path` visible?
fn visible(scene: &Scene, path: &[usize]) -> bool {
    (1..=path.len()).all(|n| scene.get(&path[..n]).is_some_and(|e| e.visible))
}

fn tops(scene: &Scene, edit: Reshape) -> Vec<Top> {
    match edit {
        Reshape::Rename { path, name } => {
            let (Some(old), Some((_, above))) = (scene.draw_name(path), path.split_last()) else {
                return Vec::new();
            };
            let new = joined(&scene.draw_name(above).unwrap_or_default(), name);
            let shown = visible(scene, above);
            vec![Top {
                path: path.to_vec(),
                old,
                new,
                order: order(path),
                shown: [shown, shown],
            }]
        }
        Reshape::Move { paths, parent, at } => {
            let mut all = top_level(paths);
            all.retain(|p| scene.get(p).is_some());
            let parent = parent.unwrap_or(&[]);
            // (It is refused: nothing goes into itself.)
            if all.iter().any(|p| parent.starts_with(p)) {
                return Vec::new();
            }
            let len = match parent {
                [] => scene.entities.len(),
                p => match scene.get(p) {
                    Some(e) => e.children.len(),
                    None => return Vec::new(),
                },
            };
            let (above, into) = (
                scene.draw_name(parent).unwrap_or_default(),
                visible(scene, parent),
            );
            let at = at.min(len);
            let top = |(k, path): (usize, Vec<usize>)| {
                let name = &scene.get(&path)?.name;
                let mut order = order(parent);
                order.push((2 * at, k));
                Some(Top {
                    old: scene.draw_name(&path)?,
                    new: joined(&above, name),
                    order,
                    shown: [visible(scene, &path[..path.len() - 1]), into],
                    path,
                })
            };
            all.into_iter().enumerate().filter_map(top).collect()
        }
    }
}

/// The entities of a file that have `e`'s own data: `e`, and those its
/// instance adds to its prefab, with what is under them. In the order
/// [`own_refs`] and [`own_refs_mut`] share: blocks, a portal's cells, and of
/// an instance what each override changes and adds.
///
/// `f` gets each reference, whether it is a portal's cell, and what `./` is
/// relative to where it is written (`scope` for `e`'s own).
fn own_refs<'a>(
    e: &'a Entity,
    name: &str,
    scope: Option<&str>,
    lib: &Library,
    f: &mut dyn FnMut(&'a str, bool, Option<&str>),
) {
    for field in e.blocks().flat_map(|b| &b.fields) {
        for r in field.value.refs() {
            f(r, false, scope);
        }
    }
    if let Some(VisComponent::Portal { a, b, .. }) = &e.vis {
        f(a, true, scope);
        f(b, true, scope);
    }
    let Some(inst) = e.prefab.as_ref().filter(|i| !i.overrides.is_empty()) else {
        return;
    };
    let root = lib.prefabs.get(&inst.path);
    let inner = root.map(|p| joined(name, &p.root.name));
    let inner = inner.as_deref();
    for o in &inst.overrides {
        let blocks = o.blocks.iter().flat_map(|b| &b.fields);
        for field in o.props.iter().chain(blocks) {
            for r in field.value.refs() {
                f(r, false, inner);
            }
        }
        for added in &o.added {
            let under = target_path(&o.target);
            let above = inner.unwrap_or(name);
            let above = match &under[..] {
                "" => above.to_string(),
                under => joined(above, under),
            };
            own_tree(added, &above, inner, lib, f);
        }
    }
}

fn own_tree<'a>(
    e: &'a Entity,
    above: &str,
    scope: Option<&str>,
    lib: &Library,
    f: &mut dyn FnMut(&'a str, bool, Option<&str>),
) {
    let name = joined(above, &e.name);
    own_refs(e, &name, scope, lib, f);
    for c in &e.children {
        own_tree(c, &name, scope, lib, f);
    }
}

/// [`own_refs`], to change them.
fn own_refs_mut(e: &mut Entity, f: &mut dyn FnMut(&mut String)) {
    for field in e.blocks_mut().flat_map(|b| &mut b.fields) {
        field.value.each_ref_mut("", &mut |_, r| f(r));
    }
    if let Some(VisComponent::Portal { a, b, .. }) = &mut e.vis {
        f(a);
        f(b);
    }
    for o in e.prefab.iter_mut().flat_map(|i| &mut i.overrides) {
        let blocks = o.blocks.iter_mut().flat_map(|b| &mut b.fields);
        for field in o.props.iter_mut().chain(blocks) {
            field.value.each_ref_mut("", &mut |_, r| f(r));
        }
        for added in &mut o.added {
            own_tree_mut(added, f);
        }
    }
}

fn own_tree_mut(e: &mut Entity, f: &mut dyn FnMut(&mut String)) {
    own_refs_mut(e, f);
    for c in &mut e.children {
        own_tree_mut(c, f);
    }
}

/// An entity of the document that holds references.
struct Holder {
    path: Vec<usize>,
    name: String,
    /// The [`Top`] it goes with.
    goes: Option<usize>,
}

/// A reference of the document.
struct Said<'a> {
    holder: usize,
    /// Which of the holder's ([`own_refs`]).
    nth: usize,
    text: &'a str,
    portal: bool,
    /// What it is relative to, when it is written so.
    scope: Option<String>,
    /// The path from the root it stands for, when that is what is written.
    whole: Option<String>,
}

impl Said<'_> {
    fn path(&self) -> &str {
        self.whole.as_deref().unwrap_or(self.text)
    }
}

/// The references of the document, and who holds them.
struct Collect<'a, 'l> {
    lib: &'l Library,
    refs: Refs,
    /// What `./` of the document's own is relative to.
    scope: Option<&'a str>,
    tops: HashMap<&'l [usize], usize>,
    holders: Vec<Holder>,
    said: Vec<Said<'a>>,
}

impl<'a> Collect<'a, '_> {
    fn visit(
        &mut self,
        e: &'a Entity,
        path: &mut Vec<usize>,
        name: &mut String,
        goes: Option<usize>,
    ) {
        crate::tally::visit();
        let goes = goes.or_else(|| self.tops.get(&path[..]).copied());
        let (holder, lib, refs) = (self.holders.len(), self.lib, self.refs);
        let (said, mut nth) = (&mut self.said, 0);
        let before = said.len();
        own_refs(e, name, self.scope, lib, &mut |text, portal, scope| {
            let at = nth;
            nth += 1;
            if text.is_empty() {
                return;
            }
            let own = text == "." || text.starts_with("./");
            let (scope, whole) = match (portal, own, scope) {
                (true, ..) => (None, None),
                (false, true, Some(scope)) => (Some(scope), Some(absolute(text, scope))),
                // (Of no prefab it names nothing, and in a prefab a whole
                // path is one of the scene it will be in.)
                (false, true, None) => return,
                (false, false, _) if refs == Refs::Prefab => return,
                (false, false, _) => (None, None),
            };
            said.push(Said {
                holder,
                nth: at,
                text,
                portal,
                scope: scope.map(String::from),
                whole,
            });
        });
        if said.len() > before {
            self.holders.push(Holder {
                path: path.clone(),
                name: name.clone(),
                goes,
            });
        }
        for (i, c) in e.children.iter().enumerate() {
            let len = name.len();
            path.push(i);
            name.push('/');
            name.push_str(&c.name);
            self.visit(c, path, name, goes);
            name.truncate(len);
            path.pop();
        }
    }
}

/// The entities one path names.
#[derive(Clone, Default)]
struct Hit {
    total: usize,
    visible: usize,
    /// How many of them go with no [`Top`], and with each.
    stays: usize,
    goes: Vec<(usize, usize)>,
    /// What the first goes with, and the first visible one.
    first: Option<usize>,
    first_visible: Option<usize>,
}

impl Hit {
    fn add(&mut self, goes: Option<usize>, shown: bool) {
        if self.total == 0 {
            self.first = goes;
        }
        self.total += 1;
        if shown {
            if self.visible == 0 {
                self.first_visible = goes;
            }
            self.visible += 1;
        }
        match goes {
            None => self.stays += 1,
            Some(top) => match self.goes.iter_mut().find(|g| g.0 == top) {
                Some(g) => g.1 += 1,
                None => self.goes.push((top, 1)),
            },
        }
    }

    /// What the one entity that is meant goes with: the only one of that
    /// path, or else the only visible one. `None` when none is meant.
    fn meant(&self) -> Option<Option<usize>> {
        match (self.total, self.visible) {
            (1, _) => Some(self.first),
            (_, 1) => Some(self.first_visible),
            _ => None,
        }
    }
}

/// Which entities and parts of instances the paths in `wanted` name.
struct Index<'a, 'l> {
    lib: &'l Library,
    tops: &'l HashMap<&'l [usize], usize>,
    wanted: HashMap<&'a str, Hit>,
    /// The paths something wanted is under: no other is gone into.
    above: HashSet<&'a str>,
}

impl Index<'_, '_> {
    fn of<'a, 'l>(
        scene: &Scene,
        lib: &'l Library,
        tops: &'l HashMap<&'l [usize], usize>,
        wanted: impl Iterator<Item = &'a str>,
    ) -> HashMap<&'a str, Hit> {
        let mut index = Index {
            lib,
            tops,
            wanted: HashMap::new(),
            above: HashSet::new(),
        };
        for path in wanted {
            index.wanted.insert(path, Hit::default());
            let cuts = path.match_indices('/').map(|(at, _)| &path[..at]);
            index.above.extend(cuts);
        }
        if !index.wanted.is_empty() {
            let (mut path, mut name) = (Vec::new(), String::new());
            let mut around = Around::default();
            for (i, e) in scene.entities.iter().enumerate() {
                path.push(i);
                name.clone_from(&e.name);
                index.visit(e, &mut path, &mut name, None, true, &mut around);
                path.pop();
            }
        }
        index.wanted
    }

    fn visit(
        &mut self,
        e: &Entity,
        path: &mut Vec<usize>,
        name: &mut String,
        goes: Option<usize>,
        shown: bool,
        around: &mut Around,
    ) {
        crate::tally::visit();
        let goes = goes.or_else(|| self.tops.get(&path[..]).copied());
        let shown = shown && e.visible;
        if let Some(hit) = self.wanted.get_mut(name.as_str()) {
            hit.add(goes, shown);
        }
        if !self.above.contains(name.as_str()) {
            return;
        }
        let len = name.len();
        if let Some(inst) = &e.prefab {
            let lib = self.lib;
            lib.inside(inst, around, |root, around| {
                path.push(PARTS);
                name.push('/');
                name.push_str(&root.name);
                self.visit(root, path, name, goes, shown, around);
                name.truncate(len);
                path.pop();
            });
        }
        for (i, c) in e.children.iter().enumerate() {
            path.push(i);
            name.push('/');
            name.push_str(&c.name);
            let out = around.go(around.file_of(c));
            self.visit(c, path, name, goes, shown, around);
            around.back(out);
            name.truncate(len);
            path.pop();
        }
    }
}

/// `path`, `old` or something under it, as it is under `new`.
fn under(path: &str, old: &str, new: &str) -> Option<String> {
    let rest = path.strip_prefix(old)?;
    (rest.is_empty() || rest.starts_with('/')).then(|| format!("{new}{rest}"))
}

/// What `edit` changes of the references of `scene`, a document whose
/// references are written as `refs` says. Asked before the edit is done; the
/// scene is as it was.
pub fn plan(scene: &Scene, edit: Reshape, refs: Refs, lib: &Library) -> Result<Follow, Clash> {
    let tops = tops(scene, edit);
    let moved: Vec<(String, String)> = tops
        .iter()
        .filter(|t| t.old != t.new)
        .map(|t| (t.old.clone(), t.new.clone()))
        .collect();
    let portals = has_portals(&scene.entities);
    // (With every name as it was, only the order of the cells can change.)
    if tops.is_empty() || moved.is_empty() && !portals {
        return Ok(Follow::default());
    }
    let by_path: HashMap<&[usize], usize> = tops
        .iter()
        .enumerate()
        .map(|(i, t)| (&t.path[..], i))
        .collect();
    let root = scene.entities.first().map(|e| e.name.as_str());
    let mut all = Collect {
        lib,
        refs,
        scope: root.filter(|_| refs == Refs::Prefab),
        tops: by_path.clone(),
        holders: Vec::new(),
        said: Vec::new(),
    };
    let (mut path, mut name) = (Vec::new(), String::new());
    for (i, e) in scene.entities.iter().enumerate() {
        path.push(i);
        name.clone_from(&e.name);
        all.visit(e, &mut path, &mut name, None);
        path.pop();
    }
    let Collect { holders, said, .. } = all;

    // Each reference with what it names now, and where that will be.
    let named = Index::of(
        scene,
        lib,
        &by_path,
        said.iter().filter(|s| !s.portal).map(Said::path),
    );
    let then: Vec<Option<String>> = said
        .iter()
        .map(|s| {
            let hit = named.get(s.path()).filter(|_| !s.portal)?;
            match hit.meant()? {
                None => Some(s.path().to_string()),
                Some(i) => under(s.path(), &tops[i].old, &tops[i].new),
            }
        })
        .collect();

    // How many entities have each of those paths after the edit: those that
    // stay and have it, and those that come to it.
    let mut come: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, t) in tops.iter().enumerate() {
        come.entry(&t.new).or_default().push(i);
    }
    let arriving = |to: &str| {
        let cuts = to.match_indices('/').map(|(at, _)| at);
        let mut all = Vec::new();
        for at in cuts.chain([to.len()]) {
            for &i in come.get(&to[..at]).into_iter().flatten() {
                all.push((i, format!("{}{}", tops[i].old, &to[at..])));
            }
        }
        all
    };
    let arriving: HashMap<&str, Vec<(usize, String)>> = then
        .iter()
        .flatten()
        .map(|to| (&to[..], arriving(to)))
        .collect();
    let was = arriving.values().flatten().map(|(_, was)| &was[..]);
    let found = Index::of(scene, lib, &by_path, arriving.keys().copied().chain(was));

    let mut new: Vec<Option<String>> = vec![None; said.len()];
    for (n, (s, to)) in said.iter().zip(&then).enumerate() {
        let Some(to) = to else { continue };
        let holder = &holders[s.holder];
        if to.is_empty() {
            return Err(Clash::Unnamed {
                holder: holder.name.clone(),
            });
        }
        let stays = found.get(&to[..]).map_or(0, |h| h.stays);
        let comes = arriving[&to[..]].iter().map(|(i, was)| {
            let goes = found.get(&was[..]).map_or(&[][..], |h| &h.goes);
            goes.iter().find(|g| g.0 == *i).map_or(0, |g| g.1)
        });
        if stays + comes.sum::<usize>() > named[s.path()].total {
            return Err(Clash::Two {
                name: to.clone(),
                holder: holder.name.clone(),
            });
        }
        let text = match &s.scope {
            // (The instance it is in may be what goes.)
            Some(scope) => {
                let goes = holder.goes.map(|i| &tops[i]);
                let scope = goes.and_then(|t| under(scope, &t.old, &t.new));
                let scope = scope.as_deref().or(s.scope.as_deref()).unwrap_or_default();
                relative(to, scope).unwrap_or_else(|| to.clone())
            }
            None => to.clone(),
        };
        if text != s.text {
            new[n] = Some(text);
        }
    }

    if portals && said.iter().any(|s| s.portal) {
        link_portals(scene, lib, &tops, &holders, &said, &mut new)?;
    }

    let mut writes: Vec<Write> = Vec::new();
    let mut last = None;
    for (s, new) in said.iter().zip(new) {
        let Some(new) = new else { continue };
        if last != Some(s.holder) {
            last = Some(s.holder);
            let at = holders[s.holder].path.clone();
            writes.push(Write {
                at,
                new: Vec::new(),
            });
        }
        let of = writes.last_mut().expect("just pushed");
        of.new.push((s.nth, new));
    }
    Ok(Follow { writes, moved })
}

/// A cell: its name, whether it is hidden, and where in the order it is.
type Cell = (String, bool, Vec<(usize, usize)>);

/// What each portal says after the edit, to go on meaning the cell it means.
fn link_portals(
    scene: &Scene,
    lib: &Library,
    tops: &[Top],
    holders: &[Holder],
    said: &[Said],
    new: &mut [Option<String>],
) -> Result<(), Clash> {
    let rooms = Room::all(&scene.entities, lib);
    // Each cell as it will be.
    let after: Vec<Cell> = rooms
        .iter()
        .map(|r| {
            let top = tops.iter().find(|t| r.at.starts_with(&t.path));
            let Some(t) = top else {
                return (r.name.clone(), r.hidden.is_some(), order(&r.at));
            };
            let name = under(&r.name, &t.old, &t.new).unwrap_or_else(|| r.name.clone());
            // (Hidden by what is above the one that goes, it is left behind.)
            let depth = t.old.split('/').count() - 1;
            let own = r.hidden.is_some_and(|d| d >= depth);
            let mut at = t.order.clone();
            at.extend(order(&r.at[t.path.len()..]));
            (name, own || !t.shown[1], at)
        })
        .collect();
    let mut sorted: Vec<usize> = (0..rooms.len()).collect();
    sorted.sort_by(|&a, &b| (after[a].1, &after[a].2, a).cmp(&(after[b].1, &after[b].2, b)));
    let first = |name: &str| {
        let mut all = sorted.iter().copied();
        all.find(|&i| name_matches(&after[i].0, name))
    };
    for (s, new) in said.iter().zip(new).filter(|(s, _)| s.portal) {
        let Some(meant) = rooms.iter().position(|r| name_matches(&r.name, s.text)) else {
            continue;
        };
        let whole = &after[meant].0;
        let clash = || Clash::Cell {
            cell: rooms[meant].name.clone(),
            holder: holders[s.holder].name.clone(),
        };
        // (Two cells of one path are told apart by nothing.)
        let had = rooms.iter().filter(|r| r.name == rooms[meant].name).count();
        if after.iter().filter(|r| r.0 == *whole).count() > had {
            return Err(clash());
        }
        if first(s.text) == Some(meant) {
            continue;
        }
        // As long an end of the new path as was written, or the next longer
        // one that says it.
        let cuts: Vec<usize> = whole.match_indices('/').map(|(at, _)| at + 1).collect();
        let ends: Vec<&str> = std::iter::once(0)
            .chain(cuts)
            .rev()
            .map(|at| &whole[at..])
            .collect();
        let as_long = s.text.split('/').count().min(ends.len()) - 1;
        let end = ends[as_long..].iter().find(|e| first(e) == Some(meant));
        *new = Some(end.ok_or_else(clash)?.to_string());
    }
    Ok(())
}

/// Do references or portals in `entities`, the content of another file, name
/// any of `moved` ([`Follow::moved`]) by the path it had?
pub fn still_names(entities: &[Entity], moved: &[(String, String)], lib: &Library) -> bool {
    let mut any = false;
    let mut look = |e: &Entity, name: &str| {
        own_refs(e, name, None, lib, &mut |r, portal, scope| {
            // (`./x` in what an instance changes is from its prefab's root.)
            let whole = scope.and_then(|root| match r.strip_prefix("./") {
                Some(rest) => Some(joined(root, rest)),
                None => (r == ".").then(|| root.to_string()),
            });
            let r = whole.as_deref().unwrap_or(r);
            any |= moved.iter().any(|(old, new)| match portal {
                // (A cell by the end of its path.)
                true => {
                    under(r, old, new).is_some() || name_matches(old, r) && !name_matches(new, r)
                }
                false => under(r, old, new).is_some(),
            });
        });
    };
    each_named(entities, "", &mut look);
    any
}

/// Do references or overrides in `entities` name, in an instance of the prefab
/// `of`, the part that was at `from` (a path from its root's name, as
/// [`Follow::moved`] has it for the prefab's own document)?
pub fn still_names_part(
    entities: &[Entity],
    of: &str,
    from: &str,
    to: &str,
    lib: &Library,
) -> bool {
    let (root, part) = from.split_once('/').unwrap_or((from, ""));
    let mut instances = Vec::new();
    let mut any = false;
    each_named(entities, "", &mut |e, name| {
        let inst = e.prefab.as_ref().filter(|i| i.path == of);
        if let Some(inst) = inst {
            instances.push(joined(name, root));
            any |= !part.is_empty() && changes_part(inst, part);
        }
    });
    let olds = instances.iter().map(|at| match part {
        "" => (at.clone(), to.to_string()),
        part => (joined(at, part), to.to_string()),
    });
    let olds: Vec<(String, String)> = olds.collect();
    any || !olds.is_empty() && still_names(entities, &olds, lib)
}

fn changes_part(inst: &PrefabInstance, part: &str) -> bool {
    let mut targets = inst.overrides.iter().map(|o| target_path(&o.target));
    targets.any(|t| under(&t, part, "").is_some())
}

/// Every entity of `entities` with its name path. (Not those an instance adds:
/// [`own_refs`] has them with the instance.)
fn each_named(entities: &[Entity], above: &str, f: &mut dyn FnMut(&Entity, &str)) {
    for e in entities {
        let name = joined(above, &e.name);
        f(e, &name);
        each_named(&e.children, &name, f);
    }
}
