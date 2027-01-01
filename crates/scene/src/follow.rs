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
//! - It is decided by the scene as it will be, on every target: what a
//!   reference meant there it means still, or the edit is a [`Clash`] and
//!   nothing is to be changed.
//! - A portal names a cell by the end of its path and means the first shown that
//!   ends so. It goes on meaning the same cell, by a longer end where it must.
//!
//! Only the document given is looked at. What another file says of it is for
//! [`still_names`] and [`still_names_part`].

use std::collections::{HashMap, HashSet};

use crate::changes::{absolute, relative, target_path};
use crate::clip::{EVERY_TARGET, On, Refs, Room, has_portals, top_level};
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
    /// The references that meant nothing, or two entities, and that the edit
    /// gives something to mean: who holds each, and what it says.
    pub gained: Vec<(String, String)>,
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
    /// `name` is one entity on some platforms and another on others, and only
    /// one of them would go.
    Split { name: String, holder: String },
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
            Clash::Split { name, holder } => write!(
                f,
                "`{holder}` refers to `{name}`, which is one entity on some platforms and another \
                 on others, and only one of them would go: move both together, or clear the \
                 reference first"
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
    /// Where all above it is, where it is and where it goes.
    shown: [On; 2],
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

/// Where all of `path` is.
fn shown_at(scene: &Scene, path: &[usize]) -> On {
    let above = (1..=path.len()).map(|n| scene.get(&path[..n]).map_or(On::NOWHERE, On::of));
    above.fold(On::EVERY, On::and)
}

fn tops(scene: &Scene, edit: Reshape) -> Vec<Top> {
    match edit {
        Reshape::Rename { path, name } => {
            let (Some(old), Some((_, above))) = (scene.draw_name(path), path.split_last()) else {
                return Vec::new();
            };
            let new = joined(&scene.draw_name(above).unwrap_or_default(), name);
            let shown = shown_at(scene, above);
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
                shown_at(scene, parent),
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
                    shown: [shown_at(scene, &path[..path.len() - 1]), into],
                    path,
                })
            };
            all.into_iter().enumerate().filter_map(top).collect()
        }
    }
}

/// What [`own_refs`] tells.
type Refer<'a, 'f> = dyn FnMut(&'a str, Option<&[String]>, Option<&str>) + 'f;

/// The entities of a file that have `e`'s own data: `e`, and those its
/// instance adds to its prefab, with what is under them. In the order
/// [`own_refs`] and [`own_refs_mut`] share: blocks, a portal's cells, and of
/// an instance what each override changes and adds.
///
/// `f` gets each reference; of a portal's cell, the roots of the prefab
/// instances the portal is in (`within` for `e`'s own, as
/// [`Room::within`]); and what `./` is relative to where it is written
/// (`scope` for `e`'s own).
fn own_refs<'a>(
    e: &'a Entity,
    name: &str,
    scope: Option<&str>,
    within: &mut Vec<String>,
    lib: &Library,
    f: &mut Refer<'a, '_>,
) {
    for field in e.blocks().flat_map(|b| &b.fields) {
        for r in field.value.refs() {
            f(r, None, scope);
        }
    }
    if let Some(VisComponent::Portal { a, b, .. }) = &e.vis {
        f(a, Some(within), scope);
        f(b, Some(within), scope);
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
                f(r, None, inner);
            }
        }
        for added in &o.added {
            let under = target_path(&o.target);
            let above = inner.unwrap_or(name);
            let above = match &under[..] {
                "" => above.to_string(),
                under => joined(above, under),
            };
            within.extend(inner.map(String::from));
            own_tree(added, &above, inner, within, lib, f);
            if inner.is_some() {
                within.pop();
            }
        }
    }
}

fn own_tree<'a>(
    e: &'a Entity,
    above: &str,
    scope: Option<&str>,
    within: &mut Vec<String>,
    lib: &Library,
    f: &mut Refer<'a, '_>,
) {
    let name = joined(above, &e.name);
    own_refs(e, &name, scope, within, lib, f);
    for c in &e.children {
        own_tree(c, &name, scope, within, lib, f);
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
    /// For a portal's cell: the instances the portal is in.
    portal: Option<Vec<String>>,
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
        let within = &mut Vec::new();
        own_refs(
            e,
            name,
            self.scope,
            within,
            lib,
            &mut |text, portal, scope| {
                let at = nth;
                nth += 1;
                if text.is_empty() {
                    return;
                }
                let own = text == "." || text.starts_with("./");
                let (scope, whole) = match (portal.is_some(), own, scope) {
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
                    portal: portal.map(<[String]>::to_vec),
                    scope: scope.map(String::from),
                    whole,
                });
            },
        );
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

/// One of the entities a path names.
#[derive(Clone, Copy)]
struct Named {
    /// Which one: the same wherever it is listed.
    id: u32,
    /// The [`Top`] it goes with.
    goes: Option<usize>,
    /// The targets it is shown on, and those it will be on.
    shown: [u8; 2],
}

/// The only one of `all` shown on the target of `bit`: what a reference means
/// there. `when` is 0 before the edit and 1 after.
fn only(all: &[Named], when: usize, bit: u8) -> Option<Named> {
    let mut shown = all.iter().filter(|e| e.shown[when] & bit != 0);
    let first = shown.next();
    first.filter(|_| shown.next().is_none()).copied()
}

/// The bits of the targets.
fn targets() -> impl Iterator<Item = u8> {
    (0..8).map(|i| 1 << i).filter(|bit| bit & EVERY_TARGET != 0)
}

/// Which entities and parts of instances the paths in `wanted` name.
struct Index<'a, 'l> {
    lib: &'l Library,
    tops: &'l [Top],
    by_place: &'l HashMap<&'l [usize], usize>,
    wanted: HashMap<&'a str, Vec<Named>>,
    /// The paths something wanted is under: no other is gone into.
    above: HashSet<&'a str>,
    next: u32,
}

impl Index<'_, '_> {
    fn of<'a, 'l>(
        scene: &Scene,
        lib: &'l Library,
        tops: &'l [Top],
        by_place: &'l HashMap<&'l [usize], usize>,
        wanted: impl Iterator<Item = &'a str>,
    ) -> HashMap<&'a str, Vec<Named>> {
        let mut index = Index {
            lib,
            tops,
            by_place,
            wanted: HashMap::new(),
            above: HashSet::new(),
            next: 0,
        };
        for path in wanted {
            index.wanted.insert(path, Vec::new());
            let cuts = path.match_indices('/').map(|(at, _)| &path[..at]);
            index.above.extend(cuts);
        }
        if !index.wanted.is_empty() {
            let (mut path, mut name) = (Vec::new(), String::new());
            let mut around = Around::default();
            for (i, e) in scene.entities.iter().enumerate() {
                path.push(i);
                name.clone_from(&e.name);
                let shown = [On::EVERY; 2];
                index.visit(e, &mut path, &mut name, None, shown, &mut around);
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
        mut goes: Option<usize>,
        mut shown: [On; 2],
        around: &mut Around,
    ) {
        crate::tally::visit();
        if goes.is_none()
            && let Some(&top) = self.by_place.get(&path[..])
        {
            goes = Some(top);
            shown[1] = self.tops[top].shown[1];
        }
        let own = On::of(e);
        shown = shown.map(|above| above.and(own));
        if let Some(named) = self.wanted.get_mut(name.as_str()) {
            let id = self.next;
            let shown = shown.map(|on| on.named(e));
            named.push(Named { id, goes, shown });
            self.next += 1;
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

/// Every end of `path` at a `/`, and `path` itself: the places something
/// above it, or it, can be.
fn places(path: &str) -> impl Iterator<Item = usize> {
    let cuts = path.match_indices('/').map(|(at, _)| at);
    cuts.chain([path.len()])
}

/// The paths of what goes, by where each was and where it will be.
struct Ways<'a> {
    tops: &'a [Top],
    old: HashMap<&'a str, Vec<usize>>,
    new: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Ways<'a> {
    fn new(tops: &'a [Top]) -> Ways<'a> {
        let (mut old, mut new) = (HashMap::new(), HashMap::new());
        for (i, t) in tops.iter().enumerate() {
            old.entry(&t.old[..]).or_insert_with(Vec::new).push(i);
            new.entry(&t.new[..]).or_insert_with(Vec::new).push(i);
        }
        Ways { tops, old, new }
    }

    /// The paths what is at `path` may be at afterwards: that one, and one for
    /// each of the things that go it may be with.
    fn may_be(&self, path: &str) -> Vec<String> {
        let mut all = vec![path.to_string()];
        for at in places(path) {
            for &i in self.old.get(&path[..at]).into_iter().flatten() {
                all.push(format!("{}{}", self.tops[i].new, &path[at..]));
            }
        }
        all
    }

    /// What may come to `to`: with which of the things that go, and from where.
    fn arriving(&self, to: &str) -> Vec<(usize, String)> {
        let mut all = Vec::new();
        for at in places(to) {
            for &i in self.new.get(&to[..at]).into_iter().flatten() {
                all.push((i, format!("{}{}", self.tops[i].old, &to[at..])));
            }
        }
        all
    }

    /// The entities at `to` afterwards: those that stay there, and those that
    /// come.
    fn there(&self, to: &str, found: &HashMap<&str, Vec<Named>>) -> Vec<Named> {
        let at = |path: &str| found.get(path).map_or(&[][..], Vec::as_slice);
        let mut all: Vec<Named> = at(to)
            .iter()
            .filter(|e| e.goes.is_none())
            .copied()
            .collect();
        for (top, was) in self.arriving(to) {
            all.extend(at(&was).iter().filter(|e| e.goes == Some(top)));
        }
        all
    }
}

/// What becomes of the references that stand for one path.
enum Verdict {
    /// They meant nothing, or two: they stay. Do they mean something after?
    Stays {
        gains: bool,
    },
    /// They name what is at the new path now.
    To,
    Refused(Refusal),
}

#[derive(Clone, Copy)]
enum Refusal {
    Two,
    Split,
    Unnamed,
}

fn verdict(path: &str, ways: &Ways, found: &HashMap<&str, Vec<Named>>) -> (Verdict, String) {
    let was = found.get(path).map_or(&[][..], Vec::as_slice);
    // What it means: what it is on some target, or else the only one there is
    // of that path, hidden or not.
    let mut meant: Vec<Named> = Vec::new();
    let sole = (was.len() == 1).then(|| was[0]);
    for one in targets().filter_map(|bit| only(was, 0, bit)).chain(sole) {
        if !meant.iter().any(|m| m.id == one.id) {
            meant.push(one);
        }
    }
    let Some(first) = meant.first() else {
        let there = ways.there(path, found);
        let gains = targets().any(|bit| only(&there, 1, bit).is_some());
        return (Verdict::Stays { gains }, path.to_string());
    };
    let goes_to = |e: &Named| match e.goes {
        None => Some(path.to_string()),
        Some(i) => under(path, &ways.tops[i].old, &ways.tops[i].new),
    };
    let to = goes_to(first).unwrap_or_else(|| path.to_string());
    if meant
        .iter()
        .any(|e| goes_to(e).is_some_and(|other| other != to))
    {
        return (Verdict::Refused(Refusal::Split), to);
    }
    if to.is_empty() {
        return (Verdict::Refused(Refusal::Unnamed), to);
    }
    let there = ways.there(&to, found);
    let meant_is = |id: u32| meant.iter().any(|m| m.id == id);
    // On every target it means after what it meant before.
    let same = targets().all(|bit| {
        let after = only(&there, 1, bit).map(|e| e.id);
        match only(was, 0, bit) {
            // (What the edit hides is named still, if nothing else is shown.)
            Some(e) => {
                let e = there.iter().find(|t| t.id == e.id);
                e.is_some_and(|e| {
                    let hidden = || there.iter().all(|t| t.shown[1] & bit == 0);
                    after == Some(e.id) || e.shown[1] & bit == 0 && hidden()
                })
            }
            None => after.is_none_or(meant_is),
        }
    });
    // And what is meant is still the one, or the one shown somewhere.
    let told = meant.iter().all(|m| {
        let shown = |bit| only(&there, 1, bit).is_some_and(|e| e.id == m.id);
        there.len() == 1 && there[0].id == m.id || targets().any(shown)
    });
    match same && told {
        true => (Verdict::To, to),
        false => (Verdict::Refused(Refusal::Two), to),
    }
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
    // (With every name as it was, and nothing hidden or shown by it, only the
    // order of the cells can change.)
    let hides = tops.iter().any(|t| t.shown[0] != t.shown[1]);
    if tops.is_empty() || moved.is_empty() && !hides && !portals {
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

    // The entities of every path that is said, will be said, or is on the way
    // to one of those.
    let ways = Ways::new(&tops);
    let paths: HashSet<&str> = said
        .iter()
        .filter(|s| s.portal.is_none())
        .map(Said::path)
        .collect();
    let mut wanted: HashSet<String> = HashSet::new();
    for path in &paths {
        for to in ways.may_be(path) {
            wanted.extend(ways.arriving(&to).into_iter().map(|(_, was)| was));
            wanted.insert(to);
        }
    }
    let wanted = wanted.iter().map(String::as_str);
    let wanted = wanted.chain(paths.iter().copied());
    let found = Index::of(scene, lib, &tops, &by_path, wanted);

    let mut verdicts: HashMap<&str, (Verdict, String)> = HashMap::new();
    let mut new: Vec<Option<String>> = vec![None; said.len()];
    let mut gained = Vec::new();
    for (n, s) in said.iter().enumerate().filter(|(_, s)| s.portal.is_none()) {
        let holder = &holders[s.holder];
        let (verdict, to) = verdicts
            .entry(s.path())
            .or_insert_with(|| verdict(s.path(), &ways, &found));
        let (name, holds) = (to.clone(), holder.name.clone());
        match verdict {
            Verdict::Stays { gains } => {
                // (A `./` that goes with its holder is about what goes too.)
                if *gains && !(s.scope.is_some() && holder.goes.is_some()) {
                    gained.push((holds, s.text.to_string()));
                }
                continue;
            }
            Verdict::Refused(Refusal::Two) => {
                return Err(Clash::Two {
                    name,
                    holder: holds,
                });
            }
            Verdict::Refused(Refusal::Split) => {
                return Err(Clash::Split {
                    name,
                    holder: holds,
                });
            }
            Verdict::Refused(Refusal::Unnamed) => return Err(Clash::Unnamed { holder: holds }),
            Verdict::To => (),
        }
        let text = match &s.scope {
            // (The instance it is in may be what goes.)
            Some(scope) => {
                let goes = holder.goes.map(|i| &tops[i]);
                let scope = goes.and_then(|t| under(scope, &t.old, &t.new));
                let scope = scope.as_deref().or(s.scope.as_deref()).unwrap_or_default();
                relative(&name, scope).unwrap_or(name)
            }
            None => name,
        };
        if text != s.text {
            new[n] = Some(text);
        }
    }

    if portals && said.iter().any(|s| s.portal.is_some()) {
        link_portals(scene, lib, &tops, &holders, &said, &mut new, &mut gained)?;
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
    Ok(Follow {
        writes,
        moved,
        gained,
    })
}

/// A cell as it will be: its name, and where in the order.
type Cell = (String, Vec<(usize, usize)>);

/// What each portal says after the edit, to go on meaning the cell it means.
fn link_portals(
    scene: &Scene,
    lib: &Library,
    tops: &[Top],
    holders: &[Holder],
    said: &[Said],
    new: &mut [Option<String>],
    gained: &mut Vec<(String, String)>,
) -> Result<(), Clash> {
    let into = |at: &[usize]| tops.iter().find(|t| t.path == at).map(|t| t.shown[1].seen);
    let rooms = Room::tree(&scene.entities, lib, &into);
    let after: Vec<Cell> = rooms
        .iter()
        .map(|r| {
            let top = tops.iter().find(|t| r.at.starts_with(&t.path));
            let Some(t) = top else {
                return (r.name.clone(), order(&r.at));
            };
            let name = under(&r.name, &t.old, &t.new).unwrap_or_else(|| r.name.clone());
            let mut at = t.order.clone();
            at.extend(order(&r.at[t.path.len()..]));
            (name, at)
        })
        .collect();
    let mut sorted: Vec<usize> = (0..rooms.len()).collect();
    sorted.sort_by(|&a, &b| (&after[a].1, a).cmp(&(&after[b].1, b)));
    let shown = |i: usize, when: usize, bit: u8| rooms[i].shown[when] & bit != 0;

    let portals_of = said.iter().enumerate();
    for (n, s, within) in portals_of.filter_map(|(n, s)| Some((n, s, s.portal.as_ref()?))) {
        let holder = &holders[s.holder].name;
        // A portal looks in its own instances first, the innermost before the
        // ones around it (issue #360): the order in which it takes a cell.
        let further = |i: &usize| {
            let both = within.iter().zip(&rooms[*i].within);
            within.len() - both.take_while(|(a, b)| a == b).count()
        };
        let mut was: Vec<usize> = (0..rooms.len())
            .filter(|&i| name_matches(&rooms[i].name, s.text))
            .collect();
        was.sort_by_key(further);
        let first_was = |bit: u8| was.iter().copied().find(|&i| shown(i, 0, bit));
        let ends_so = |name: &str| {
            let all = sorted.iter().copied();
            let mut found: Vec<usize> = all.filter(|&i| name_matches(&after[i].0, name)).collect();
            found.sort_by_key(further);
            found
        };
        // The cells it means: the first shown on each target, or, shown on
        // none, the first there is.
        let mut meant: Vec<usize> = Vec::new();
        for i in targets().filter_map(first_was) {
            if !meant.contains(&i) {
                meant.push(i);
            }
        }
        let drawn = !meant.is_empty();
        meant.extend(was.first().filter(|_| !drawn));
        let Some(&one) = meant.first() else {
            let found = ends_so(s.text);
            if targets().any(|bit| found.iter().any(|&i| shown(i, 1, bit))) {
                gained.push((holder.clone(), s.text.to_string()));
            }
            continue;
        };
        let clash = |cell: usize| Clash::Cell {
            cell: rooms[cell].name.clone(),
            holder: holder.clone(),
        };
        // (Two cells of one path are told apart by nothing.)
        for &x in &meant {
            let count = |when: usize, bit: u8| {
                let name = |i: usize| match when {
                    0 => &rooms[i].name,
                    _ => &after[i].0,
                };
                let same = (0..rooms.len()).filter(|&i| *name(i) == *name(x));
                same.filter(|&i| shown(i, when, bit)).count()
            };
            let more = targets().any(|bit| count(1, bit) > count(0, bit).max(1));
            let all = |name: &str, of: &mut dyn Iterator<Item = &String>| {
                of.filter(|n| *n == name).count()
            };
            let hidden = rooms[x].shown[1] == 0
                && all(&after[x].0, &mut after.iter().map(|c| &c.0))
                    > all(&rooms[x].name, &mut rooms.iter().map(|r| &r.name));
            if more || hidden {
                return Err(clash(x));
            }
        }
        // Does `text` say, on every target, what was said before?
        let says = |text: &str| {
            let found = ends_so(text);
            let same = targets().all(|bit| {
                let now = found.iter().copied().find(|&i| shown(i, 1, bit));
                match first_was(bit) {
                    // (What the edit hides is named still.)
                    Some(x) => now == Some(x) || !shown(x, 1, bit) && now.is_none(),
                    None => now.is_none_or(|i| meant.contains(&i)),
                }
            });
            let anywhere = meant.iter().any(|&x| rooms[x].shown[1] != 0);
            same && (drawn && anywhere || found.first() == Some(&one))
        };
        if says(s.text) {
            continue;
        }
        // As long an end of the new path as was written, or the next longer
        // one that says it.
        let whole = &after[one].0;
        let cuts: Vec<usize> = whole.match_indices('/').map(|(at, _)| at + 1).collect();
        let ends: Vec<&str> = std::iter::once(0)
            .chain(cuts)
            .rev()
            .map(|at| &whole[at..])
            .collect();
        let as_long = s.text.split('/').count().min(ends.len()) - 1;
        let end = ends[as_long..].iter().find(|e| says(e));
        new[n] = Some(end.ok_or_else(|| clash(one))?.to_string());
    }
    Ok(())
}

/// Do references or portals in `entities`, the content of another file, name
/// any of `moved` ([`Follow::moved`]) by the path it had?
pub fn still_names(entities: &[Entity], moved: &[(String, String)], lib: &Library) -> bool {
    let mut any = false;
    let mut look = |e: &Entity, name: &str| {
        let within = &mut Vec::new();
        own_refs(e, name, None, within, lib, &mut |r, portal, scope| {
            // (`./x` in what an instance changes is from its prefab's root.)
            let whole = scope.and_then(|root| match r.strip_prefix("./") {
                Some(rest) => Some(joined(root, rest)),
                None => (r == ".").then(|| root.to_string()),
            });
            let r = whole.as_deref().unwrap_or(r);
            any |= moved.iter().any(|(old, new)| match portal.is_some() {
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
