//! What changed in a scene, without comparing all of it (issue #329).
//!
//! [`Tracked`] is a [`Scene`] that notes what it hands out for writing: one
//! entity by its path ([`Tracked::get_mut`]), one but for its children
//! ([`Tracked::own`]), what is not an entity ([`Tracked::environment_mut`]),
//! or, through `DerefMut`, everything. Handing out is not changing:
//! [`diff`] compares what was noted, and only that, and gives a [`Patch`]:
//! the smallest edits that turn one scene into another. Applying a patch
//! gives the one that takes it back, which is what an undo step holds.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use trino_scene::{Entity, Environment, Scene, Transform, tally};

/// A number no other content of anything has.
pub fn new_rev() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// A value with a revision: another one after it was handed out for writing,
/// whoever took it and whatever they did. What is made from the value keeps
/// the revision to know when to be made again, so a panel that shows it on
/// every frame reads it, and asks to write only when it has a change.
///
/// A thread that works from it takes it [`shared`](Noted::shared), not a copy.
#[derive(Debug)]
pub struct Noted<T> {
    value: Arc<T>,
    rev: u64,
}

impl<T> Noted<T> {
    pub fn new(value: T) -> Noted<T> {
        Noted {
            value: Arc::new(value),
            rev: new_rev(),
        }
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// The value as it is now, whatever is written after. Only a write while
    /// somebody still holds it makes a copy.
    pub fn shared(&self) -> Arc<T> {
        self.value.clone()
    }
}

impl<T> Deref for Noted<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: Clone> DerefMut for Noted<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.rev = new_rev();
        Arc::make_mut(&mut self.value)
    }
}

/// Where two scenes may differ. Outside of it they are equal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    /// The scene's own fields: name, groups, environment.
    head: bool,
    /// Entities, with all they contain (true) or but for their children; the
    /// empty path is all of them.
    paths: BTreeMap<Vec<usize>, bool>,
}

impl Places {
    pub fn everywhere() -> Places {
        Places {
            head: true,
            paths: BTreeMap::from([(Vec::new(), true)]),
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.head && self.paths.is_empty()
    }

    fn add(&mut self, path: &[usize], whole: bool) {
        match self.paths.get_mut(path) {
            Some(w) => *w |= whole,
            None => drop(self.paths.insert(path.to_vec(), whole)),
        }
    }

    pub fn merge(&mut self, other: &Places) {
        self.head |= other.head;
        for (p, whole) in &other.paths {
            self.add(p, *whole);
        }
    }

    /// May something in the entity at `path`, or in what it holds, have
    /// changed?
    pub fn reach(&self, path: &[usize]) -> bool {
        self.above(path) || self.paths.keys().any(|p| p.starts_with(path))
    }

    /// May the entity at `path` be another one now, or gone?
    pub fn above(&self, path: &[usize]) -> bool {
        let up = |(p, whole): (&Vec<usize>, &bool)| *whole && path.starts_with(p);
        self.paths.iter().any(up)
    }

    /// The entity at `path`, with all it holds, in the place of what was noted
    /// under it.
    pub fn gather(&mut self, path: &[usize]) {
        self.paths.retain(|p, _| !p.starts_with(path));
        self.add(path, true);
    }

    /// Is something of the scene's own in it, which no entity has?
    pub fn head(&self) -> bool {
        self.head
    }

    /// The entities with a change, in them or in what they hold, when it is
    /// not any of them: none is under another.
    pub fn entities(&self) -> Option<Vec<&[usize]>> {
        if self.paths.contains_key(&[][..]) {
            return None;
        }
        let mut tops: Vec<&[usize]> = Vec::new();
        for p in self.paths.keys() {
            // (In order: what is under a path comes right after it.)
            if !tops.last().is_some_and(|t| p.starts_with(t)) {
                tops.push(p);
            }
        }
        Some(tops)
    }

    /// May a root of `now` be in another file than the one at its place in
    /// `was`, or the list of them be another? Outside of the places the two
    /// are equal.
    pub fn refiles(&self, was: &Scene, now: &Scene) -> bool {
        let Some(paths) = self.entities() else {
            return true;
        };
        let file = |s: &Scene, i: usize| s.entities.get(i).map(|e| e.part);
        let mut roots = paths.iter().filter(|p| p.len() == 1);
        roots.any(|p| file(was, p[0]) != file(now, p[0]))
    }

    /// The entities, in the place of those noted: each root that is not the
    /// same in `a` and `b`, which have as many.
    pub fn of_roots(&mut self, a: &Scene, b: &Scene) {
        self.paths.clear();
        for (i, (x, y)) in a.entities.iter().zip(&b.entities).enumerate() {
            tally::visit();
            if x != y {
                self.paths.insert(vec![i], true);
            }
        }
    }

    /// Is it worth going to each of its entities, in a scene of `entities`?
    /// (Many, each on its own, take longer than all together.)
    pub fn few(&self, entities: usize) -> bool {
        self.paths.len() <= entities / 4
    }

    /// What to compare, each once: the paths with none above that is there
    /// with all it contains.
    fn each(&self) -> Vec<(&[usize], bool)> {
        let mut out = Vec::with_capacity(self.paths.len());
        let mut over: Option<&[usize]> = None;
        for (p, whole) in &self.paths {
            if !over.is_some_and(|t| p.starts_with(t)) {
                out.push((p.as_slice(), *whole));
                over = whole.then_some(p.as_slice()).or(over);
            }
        }
        out
    }

    /// The first difference between the two here. The places before it, where
    /// they are equal, are dropped; those after it are not looked at.
    pub fn difference(&mut self, a: &mut Scene, b: &mut Scene) -> Option<Difference> {
        if self.head {
            if !same_head(a, b) {
                return Some(Difference::Head);
            }
            self.head = false;
        }
        while let Some((path, whole)) = self.paths.first_key_value() {
            let (mut path, whole) = (path.clone(), *whole);
            let found = match (at(a, &path), at(b, &path)) {
                (Some(At::List(x)), Some(At::List(y))) => between(x, y, &mut path),
                (Some(At::One(x)), Some(At::One(y))) => in_entity(x, y, &mut path, whole),
                (None, None) => None,
                _ => Some(Difference::Shape(path.clone())),
            };
            if found.is_some() {
                return found;
            }
            self.paths.pop_first();
        }
        None
    }
}

/// One thing two scenes do not have the same. As long as it is so there is no
/// need to look for another.
#[derive(Clone, Debug, PartialEq)]
pub enum Difference {
    Head,
    /// The entity there, but for its children.
    Own(Vec<usize>),
    /// How many entities are under it (the empty path: at the top), or
    /// whether it is there.
    Shape(Vec<usize>),
}

impl Difference {
    pub fn holds(&self, a: &mut Scene, b: &mut Scene) -> bool {
        match self {
            Difference::Head => !same_head(a, b),
            Difference::Own(p) => match (a.get_mut(p), b.get_mut(p)) {
                (Some(x), Some(y)) => !same_own(x, y),
                (x, y) => x.is_some() != y.is_some(),
            },
            Difference::Shape(p) => {
                let len = |s: &mut Scene| Some(list_mut(s, p)?.len());
                len(a) != len(b)
            }
        }
    }
}

/// Are the two the same but for their children? (They give them away
/// meanwhile, so that no list of an entity's fields is kept here.)
fn same_own(a: &mut Entity, b: &mut Entity) -> bool {
    let under = [&mut *a, &mut *b].map(|e| std::mem::take(&mut e.children));
    let same = a == b;
    [a.children, b.children] = under;
    same
}

fn in_entity(
    a: &mut Entity,
    b: &mut Entity,
    path: &mut Vec<usize>,
    whole: bool,
) -> Option<Difference> {
    if !same_own(a, b) {
        return Some(Difference::Own(path.clone()));
    }
    let lists = whole.then_some((&mut a.children, &mut b.children));
    lists.and_then(|(a, b)| between(a, b, path))
}

fn between(a: &mut [Entity], b: &mut [Entity], path: &mut Vec<usize>) -> Option<Difference> {
    if a.len() != b.len() {
        return Some(Difference::Shape(path.clone()));
    }
    a.iter_mut().zip(b).enumerate().find_map(|(i, (x, y))| {
        path.push(i);
        let found = in_entity(x, y, path, true);
        path.pop();
        found
    })
}

/// Are the two equal, but for their entities?
pub fn same_head(a: &Scene, b: &Scene) -> bool {
    // Every field but the entities: a new one does not compile until it is
    // here.
    let Scene {
        version,
        name,
        requires,
        parts,
        environment,
        entities: _,
    } = a;
    *version == b.version
        && *name == b.name
        && *requires == b.requires
        && *parts == b.parts
        && *environment == b.environment
}

/// The scene being edited. Reads as a [`Scene`]; writing goes through here.
#[derive(Debug)]
pub struct Tracked {
    scene: Scene,
    touched: Places,
    /// It has instances unpacked in it ([`crate::parts`]): what somebody may
    /// edit, and nothing to keep, draw or save.
    open: bool,
}

impl Tracked {
    pub fn new(scene: Scene) -> Tracked {
        Tracked {
            scene,
            touched: Places::default(),
            open: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The scene and what is noted, with nothing noted by this: to open the
    /// instances in it (`open`), and to close them. Who does it answers for
    /// the notes.
    pub(crate) fn unnoted(&mut self, open: bool) -> (&mut Scene, &mut Places) {
        self.open = open;
        (&mut self.scene, &mut self.touched)
    }

    /// The entity at `path`, to change: only it is looked at afterwards.
    /// (`Scene::get_mut`, noted.)
    pub fn get_mut(&mut self, path: &[usize]) -> Option<&mut Entity> {
        let e = self.scene.get_mut(path)?;
        self.touched.add(path, true);
        Some(e)
    }

    /// The entity at `path` without its children, to change: what is handed
    /// out has none, and none can be given to it here. Nothing is noted when
    /// it comes back as it was, so a panel can ask on every frame.
    pub fn own(&mut self, path: &[usize]) -> Option<Own<'_>> {
        let entity = self.scene.get_mut(path)?;
        let under = std::mem::take(&mut entity.children);
        Some(Own {
            was: entity.clone(),
            entity,
            under,
            path: path.to_vec(),
            touched: &mut self.touched,
        })
    }

    /// The environment, to change.
    pub fn environment_mut(&mut self) -> &mut Environment {
        self.touched.head = true;
        &mut self.scene.environment
    }

    /// The asset groups it needs, to change.
    pub fn requires_mut(&mut self) -> &mut Vec<String> {
        self.touched.head = true;
        &mut self.scene.requires
    }

    pub fn touched(&self) -> &Places {
        &self.touched
    }

    /// What was handed out since the last call, and the scene to compare.
    pub fn take_touched(&mut self) -> (Places, &mut Scene) {
        (std::mem::take(&mut self.touched), &mut self.scene)
    }

    /// Apply `patch`; what comes back undoes it.
    pub fn apply(&mut self, patch: Patch) -> Patch {
        self.touched.merge(&patch.places());
        patch.apply(&mut self.scene)
    }
}

/// An entity handed out without its children ([`Tracked::own`]).
pub struct Own<'a> {
    entity: &'a mut Entity,
    under: Vec<Entity>,
    was: Entity,
    path: Vec<usize>,
    touched: &'a mut Places,
}

impl Deref for Own<'_> {
    type Target = Entity;
    fn deref(&self) -> &Entity {
        self.entity
    }
}

impl DerefMut for Own<'_> {
    fn deref_mut(&mut self) -> &mut Entity {
        self.entity
    }
}

impl Drop for Own<'_> {
    fn drop(&mut self) {
        // (Whoever gives it children here loses them, and is told in a test.)
        let given = std::mem::take(&mut self.entity.children);
        debug_assert!(given.is_empty(), "children given to an entity without");
        if *self.entity != self.was {
            self.touched.add(&self.path, false);
        }
        std::mem::swap(&mut self.entity.children, &mut self.under);
    }
}

impl Deref for Tracked {
    type Target = Scene;
    fn deref(&self) -> &Scene {
        &self.scene
    }
}

impl DerefMut for Tracked {
    fn deref_mut(&mut self) -> &mut Scene {
        self.touched = Places::everywhere();
        &mut self.scene
    }
}

impl PartialEq<Tracked> for Scene {
    fn eq(&self, other: &Tracked) -> bool {
        *self == other.scene
    }
}

impl PartialEq<Scene> for Tracked {
    fn eq(&self, other: &Scene) -> bool {
        self.scene == *other
    }
}

/// One edit; `path` is the entity's.
#[derive(Clone, Debug)]
enum Edit {
    /// Everything but the entities.
    Head(Box<Scene>),
    /// Where an entity is, and nothing else of it: a move of a thousand
    /// entities is a thousand of these.
    Place(Vec<usize>, Transform),
    /// An entity without its children, which stay.
    Own(Vec<usize>, Box<Entity>),
    /// In the list under `parent`: `take` entities from `at` give way to
    /// `put`.
    List {
        parent: Vec<usize>,
        at: usize,
        take: usize,
        put: Vec<Entity>,
    },
}

/// Edits, in the order they apply.
#[derive(Clone, Debug, Default)]
pub struct Patch(Vec<Edit>);

impl Patch {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `self` and then `next`, as one.
    pub fn then(mut self, next: Patch) -> Patch {
        self.0.extend(next.0);
        self
    }

    /// Where it changes a scene.
    pub fn places(&self) -> Places {
        let mut places = Places::default();
        for e in &self.0 {
            match e {
                Edit::Head(_) => places.head = true,
                Edit::Place(p, _) | Edit::Own(p, _) => places.add(p, false),
                Edit::List { parent, .. } => places.add(parent, true),
            }
        }
        places
    }

    /// Do entities only go elsewhere in the world, the same ones, with all
    /// they had?
    pub fn only_moves(&self) -> bool {
        self.0.iter().all(|e| matches!(e, Edit::Place(..)))
    }

    /// Does it leave the entity at `path` where it is among the others, and all
    /// that holds it? It does when it only edits them, too.
    fn leaves(&self, from: &Scene, to: &Scene, path: &[usize]) -> bool {
        let list = |e: &Edit| matches!(e, Edit::List { .. });
        let there = |level: usize| {
            let touched = self.touched(&path[..level]);
            touched.is_some_and(|t| !t.contains(&path[level]))
        };
        let edits = !self.0.iter().any(list) && !self.puts_in_order(from, to);
        edits || (0..path.len()).all(there)
    }

    /// Is all it does another order of one list? Rows alike that change places
    /// are edits of each, as when each is moved to where another was.
    fn puts_in_order(&self, from: &Scene, to: &Scene) -> bool {
        let edited = self.0.iter().filter_map(|e| match e {
            Edit::Place(p, _) | Edit::Own(p, _) => Some(&p[..]),
            _ => None,
        });
        let paths: Vec<&[usize]> = edited.collect();
        let Some(first) = paths.first() else {
            return false;
        };
        let both = |p: &&[usize]| p.iter().zip(*first).take_while(|(a, b)| a == b).count();
        let level = paths.iter().map(both).min().unwrap_or(0);
        // (One that holds all the others is not a row that went elsewhere.)
        let rows: Option<BTreeSet<usize>> = paths.iter().map(|p| p.get(level).copied()).collect();
        let above = &first[..level];
        rows.is_some_and(|rows| {
            let mut had: VecDeque<_> = rows.iter().map(|&i| child(from, above, i)).collect();
            rows.iter().all(|&i| {
                let now = child(to, above, i);
                let was = had.iter().position(|e| *e == now);
                // (Rows that all went one place on are each the first left.)
                was.and_then(|k| had.remove(k)).is_some()
            })
        })
    }

    /// Which children of `parent` it changes, in them or under them; `None`
    /// when it takes or puts some, there or further up.
    fn touched(&self, parent: &[usize]) -> Option<BTreeSet<usize>> {
        let mut out = BTreeSet::new();
        for e in &self.0 {
            let at = match e {
                Edit::Head(_) => continue,
                Edit::Place(p, _) | Edit::Own(p, _) => p,
                Edit::List { parent: p, at, .. } => match parent.strip_prefix(&p[..]) {
                    Some(under) if under.first().is_none_or(|i| i >= at) => return None,
                    _ => p,
                },
            };
            if at.len() > parent.len() && at.starts_with(parent) {
                out.insert(at[parent.len()]);
            }
        }
        Some(out)
    }

    /// The scene it was made for becomes the other one. A path that is not
    /// there (never, for that scene) is left out.
    pub fn apply(self, scene: &mut Scene) -> Patch {
        let mut back: Vec<Edit> = Vec::with_capacity(self.0.len());
        for edit in self.0 {
            back.extend(match edit {
                Edit::Head(mut head) => {
                    std::mem::swap(&mut head.entities, &mut scene.entities);
                    std::mem::swap(&mut *head, scene);
                    Some(Edit::Head(head))
                }
                Edit::Place(path, t) => scene.get_mut(&path).map(|e| {
                    let old = std::mem::replace(&mut e.transform, t);
                    Edit::Place(path, old)
                }),
                Edit::Own(path, mut own) => scene.get_mut(&path).map(|e| {
                    std::mem::swap(&mut own.children, &mut e.children);
                    std::mem::swap(&mut *own, e);
                    Edit::Own(path, own)
                }),
                Edit::List {
                    parent,
                    at,
                    take,
                    put,
                } => list_mut(scene, &parent).map(|list| {
                    let n = put.len();
                    let old = list.splice(at..at + take, put).collect();
                    Edit::List {
                        parent,
                        at,
                        take: n,
                        put: old,
                    }
                }),
            });
        }
        back.reverse();
        Patch(back)
    }
}

/// The `i`th of what the entity at `parent` holds, or of the scene.
fn child<'a>(scene: &'a Scene, parent: &[usize], i: usize) -> Option<&'a Entity> {
    match parent {
        [] => scene.entities.get(i),
        p => scene.get(p)?.children.get(i),
    }
}

fn list_mut<'a>(scene: &'a mut Scene, parent: &[usize]) -> Option<&'a mut Vec<Entity>> {
    match parent {
        [] => Some(&mut scene.entities),
        p => scene.get_mut(p).map(|e| &mut e.children),
    }
}

/// The way for a scene that was `to`, and is it still outside `places`, to
/// become it again: a copy of all that is in them. `None` when that is every
/// entity, or many of them: copy the scene then.
pub fn copied(to: &Scene, places: &Places, entities: usize) -> Option<Patch> {
    if places.entities().is_none() || !places.few(entities) {
        return None;
    }
    let each = places.each();
    let mut out = Vec::with_capacity(each.len() + 1);
    if places.head {
        out.push(Edit::Head(Box::new(Scene {
            entities: Vec::new(),
            name: to.name.clone(),
            requires: to.requires.clone(),
            parts: to.parts.clone(),
            environment: to.environment.clone(),
            version: to.version,
        })));
    }
    for (path, whole) in each {
        let (&at, parent) = path.split_last()?;
        let e = to.get(path)?;
        if !whole {
            let own = Entity {
                children: Vec::new(),
                ..e.clone()
            };
            out.push(Edit::Own(path.to_vec(), Box::new(own)));
            continue;
        }
        out.push(Edit::List {
            parent: parent.to_vec(),
            at,
            take: 1,
            put: vec![e.clone()],
        });
    }
    Some(Patch(out))
}

/// What turns `from` into `to`, which are equal outside `places`. (Both are
/// as they were afterwards: an entity gives its children away while its own
/// fields are compared, so that no list of its fields is kept here.)
pub fn diff(from: &mut Scene, to: &mut Scene, places: &Places) -> Patch {
    let mut out = Vec::new();
    if places.head && !same_head(from, to) {
        let entities = std::mem::take(&mut to.entities);
        out.push(Edit::Head(Box::new(to.clone())));
        to.entities = entities;
    }
    for (path, whole) in places.each() {
        let mut path = path.to_vec();
        match (at(from, &path), at(to, &path)) {
            (Some(At::List(a)), Some(At::List(b))) => lists(a, b, &mut path, &mut out),
            (Some(At::One(a)), Some(At::One(b))) => entities(a, b, &mut path, whole, &mut out),
            _ => {
                // Not the same shape above `path`: look everywhere.
                out.retain(|e| matches!(e, Edit::Head(_)));
                lists(
                    &mut from.entities,
                    &mut to.entities,
                    &mut Vec::new(),
                    &mut out,
                );
                break;
            }
        }
    }
    Patch(out)
}

/// Where the entity at `path` of `from` is in `to`, which `patch` makes of it:
/// edited where it was, or elsewhere because of what was put, taken or put in
/// another order, itself, beside it or around what holds it. No edit says what
/// it does, so it is known by what it is. `None`: it is gone, or nothing tells
/// it from another like it.
pub fn carry(
    patch: &Patch,
    from: &mut Scene,
    to: &mut Scene,
    path: &[usize],
) -> Option<Vec<usize>> {
    if patch.leaves(from, to, path) {
        return search(patch, from, to, path);
    }
    let mut own = own_of(from.get_mut(path)?);
    let (was, mut now) = (like(from, &mut own), like(to, &mut own));
    match (was.len(), now.len()) {
        (1, 1) => now.pop(),
        (a, b) if a == b && !one_went(from, to) => several_went(from, to, path),
        _ => search(patch, from, to, path),
    }
}

/// [`carry`], when several entities went elsewhere at once: the only one like
/// it, or the one of those alike that nothing else can be. Or else by what
/// holds it, when that is known and has as many alike.
fn several_went(from: &mut Scene, to: &mut Scene, path: &[usize]) -> Option<Vec<usize>> {
    let (&i, above) = path.split_last()?;
    let mut own = own_of(from.get_mut(path)?);
    let (was, mut now) = (like(from, &mut own), like(to, &mut own));
    let found = match (was.len(), now.len()) {
        (1, 1) => now.pop(),
        (a, b) if a == b => among_like(from, to, path, &was, &now),
        _ => None,
    };
    found.or_else(|| {
        let mut there = several_went(from, to, above)?;
        let (a, b) = (list_mut(from, above)?, list_mut(to, &there)?);
        // One like it came, or went, and it may be this one: of several that
        // hold the same any is as good.
        let mut alike = |list: &mut [Entity]| {
            let same = list.iter_mut().filter_map(|e| {
                own.transform = e.transform;
                same_own(e, &mut own).then_some(())
            });
            same.count()
        };
        let all = [alike(a), alike(b)];
        let equal = [&*a, &*b].map(|l| l.iter().filter(|e| **e == a[i]).count());
        if all[0] != all[1] && equal != all {
            return None;
        }
        there.push(among(a, b, i)?);
        Some(there)
    })
}

/// Which of `now` the entity at `path` is, one of `was`, which are alike, when
/// several entities went elsewhere at once: rows dragged keep their place in
/// what holds them. `None` when two have the same. (All or nothing: a place
/// that none had says that something else was done.)
fn among_like(
    from: &Scene,
    to: &Scene,
    path: &[usize],
    was: &[Vec<usize>],
    now: &[Vec<usize>],
) -> Option<Vec<usize>> {
    // (Each is compared with each. Nobody has so many cameras alike.)
    if was.len() > 256 {
        return None;
    }
    let place = |s: &Scene, p: &Vec<usize>| s.get(p).map(|e| e.transform);
    let mut left: Vec<_> = was.iter().map(|p| place(from, p)).collect();
    for p in now {
        let there = place(to, p);
        left.swap_remove(left.iter().position(|t| *t == there)?);
    }
    let here = from.get(path)?.transform;
    let mut same = now.iter().filter(|p| place(to, p) == Some(here));
    let one = same.next()?;
    same.next().is_none().then(|| one.clone())
}

/// [`carry`], when no more than one entity went elsewhere.
fn search(patch: &Patch, from: &mut Scene, to: &mut Scene, path: &[usize]) -> Option<Vec<usize>> {
    let mut at = Vec::with_capacity(path.len());
    for (level, &i) in path.iter().enumerate() {
        let parent = &path[..level];
        let touched = match at == parent {
            true => patch.touched(parent),
            false => None,
        };
        let (a, b) = (list_mut(from, parent)?, list_mut(to, &at)?);
        if i >= a.len() {
            return None;
        }
        // (Dragged, it is the only one that changes: no other is looked at.)
        let alone = touched.is_some_and(|t| !t.contains(&i) || t.len() == 1);
        let still = |b: &mut Entity| same_one(&mut a[i], b);
        let found = match alone && b.get_mut(i).is_some_and(still) {
            true => Some(i),
            false => among(a, b, i),
        };
        match found {
            Some(i) => at.push(i),
            None => match elsewhere(from, to, &path[..=level], Some(&at)) {
                Some(there) => at = there,
                // (What holds it is gone: it may have been taken out before.)
                None if level + 1 < path.len() => return elsewhere(from, to, path, None),
                None => return None,
            },
        }
    }
    Some(at)
}

/// Is `b`, in the place `a` had, the same entity after an edit?
fn same_one(a: &mut Entity, b: &mut Entity) -> bool {
    if a.name == b.name {
        return true;
    }
    let name = std::mem::replace(&mut a.name, b.name.clone());
    let renamed = same_own(a, b);
    a.name = name;
    renamed
}

/// `e` without its children.
fn own_of(e: &mut Entity) -> Entity {
    let under = std::mem::take(&mut e.children);
    let own = e.clone();
    e.children = under;
    own
}

/// Where the child `i` of `a` is among those of `b`, the same list later.
fn among(a: &mut [Entity], b: &mut [Entity], i: usize) -> Option<usize> {
    // Fewer of those equal to it: the one that went may be this one.
    let equal = |l: &[Entity]| l.iter().filter(|e| **e == a[i]).count();
    if b.len() < a.len() && (1..equal(a)).contains(&equal(b)) {
        return None;
    }
    let short = a.len().min(b.len());
    let head = (0..short).take_while(|&k| a[k] == b[k]).count();
    if i < head {
        return Some(i);
    }
    let same_end = |k: &usize| a[a.len() - 1 - k] == b[b.len() - 1 - k];
    let tail = (0..short - head).take_while(same_end).count();
    let (end, new_end) = (a.len() - tail, b.len() - tail);
    if i >= end {
        return Some(i - end + new_end);
    }
    let (a, b, i) = (&mut a[head..end], &mut b[head..new_end], i - head);
    if a.len() == b.len() {
        // One of them put after the others, or before them.
        let last = a.len() - 1;
        if a[0] == b[last] && a[1..] == b[..last] {
            return Some((i + last) % a.len() + head);
        }
        if a[last] == b[0] && a[..last] == b[1..] {
            return Some((i + 1) % a.len() + head);
        }
        // Edited where they are: in its place is itself, unless it was
        // edited to be like another one of them.
        let same = same_own(&mut a[i], &mut b[i]);
        let another = !same && a.iter_mut().any(|e| same_own(e, &mut b[i]));
        let itself = same || !another && same_one(&mut a[i], &mut b[i]);
        return itself.then_some(i + head);
    }
    // By all of it, by all but its children, by its name. Of several alike
    // that are all still there, each keeps its turn.
    let (whole, mut own) = (a[i].clone(), own_of(&mut a[i]));
    let mut find = |same: &mut dyn FnMut(&mut Entity) -> bool, twins: bool| {
        let mut of = |l: &mut [Entity]| -> Vec<usize> {
            let same = l
                .iter_mut()
                .enumerate()
                .filter_map(|(k, e)| same(e).then_some(k));
            same.collect()
        };
        let (was, now) = (of(a), of(b));
        let turn = was.iter().position(|k| *k == i)?;
        let sure = was.len() == now.len() && (twins || now.len() == 1);
        sure.then(|| now[turn] + head)
    };
    find(&mut |e| *e == whole, true)
        .or_else(|| find(&mut |e| same_own(e, &mut own), true))
        .or_else(|| find(&mut |e| e.name == whole.name, false))
}

/// Where the entity at `path` of `from` went in `to`, whatever holds it there:
/// the only one like it but for its place, or, of several, the only one that
/// went. Not under `parent`, what held it, when that is still there: there
/// [`among`] looked.
fn elsewhere(
    from: &mut Scene,
    to: &mut Scene,
    path: &[usize],
    parent: Option<&[usize]>,
) -> Option<Vec<usize>> {
    let mut own = own_of(from.get_mut(path)?);
    let place = own.transform;
    let (was, mut now) = (like(from, &mut own), like(to, &mut own));
    let at = if was.len() == 1 && now.len() == 1 {
        now.remove(0)
    } else {
        own.transform = place;
        alone(from, to, path, &mut own).filter(|at| now.contains(at))?
    };
    (Some(&at[..at.len() - 1]) != parent).then_some(at)
}

/// Where in `to` the entity at `path` of `from`, `own` with its children, is
/// when nothing else changed: without it the two are the same.
fn alone(from: &mut Scene, to: &mut Scene, path: &[usize], own: &mut Entity) -> Option<Vec<usize>> {
    let (&i, above) = path.split_last()?;
    // (In one equal to it, or beside one, that may be the one that went.)
    for level in 1..path.len() {
        if same_own(from.get_mut(&path[..level])?, own) {
            return None;
        }
    }
    let list = list_mut(from, above)?;
    let e = list.remove(i);
    let twin = list.iter_mut().any(|o| same_own(o, own));
    let mut at = Vec::new();
    let found = !twin
        && one_more(&mut from.entities, &mut to.entities, &mut at)
        && to.get(&at).is_some_and(|o| o.children == e.children);
    list_mut(from, above)?.insert(i, e);
    found.then_some(at)
}

/// Is `b` the list `a` with one entity more, in it or under one of it? `path`
/// gets where.
fn one_more(a: &mut [Entity], b: &mut [Entity], path: &mut Vec<usize>) -> bool {
    let k = a.iter().zip(&*b).take_while(|(a, b)| a == b).count();
    path.push(k);
    if a.len() + 1 == b.len() {
        return a[k..] == b[k + 1..];
    }
    a.len() == b.len()
        && k < a.len()
        && a[k + 1..] == b[k + 1..]
        && same_own(&mut a[k], &mut b[k])
        && one_more(&mut a[k].children, &mut b[k].children, path)
}

/// Does one entity, with what is under it, put elsewhere make `to` of `from`?
/// (Its place in the world may be another one too.)
fn one_went(from: &mut Scene, to: &mut Scene) -> bool {
    // The first difference is where it was or where it is; or in one that
    // holds it, unless that one is it and another like it came after.
    let mut at = Vec::new();
    loop {
        let (Some(a), Some(b)) = (list_mut(from, &at), list_mut(to, &at)) else {
            return false;
        };
        let k = a.iter().zip(&*b).take_while(|(a, b)| a == b).count();
        let under = k < a.len() && k < b.len() && same_own(&mut a[k], &mut b[k]);
        at.push(k);
        if went(from, to, &at) || went(to, from, &at) {
            return true;
        }
        if !under {
            return false;
        }
    }
}

/// Is the entity at `path` of `a` the only one that is elsewhere in `b`?
fn went(a: &mut Scene, b: &mut Scene, path: &[usize]) -> bool {
    let (&i, above) = path.split_last().expect("a path of an entity");
    let Some(list) = list_mut(a, above).filter(|l| i < l.len()) else {
        return false;
    };
    let mut e = list.remove(i);
    let mut at = Vec::new();
    let found = one_more(&mut a.entities, &mut b.entities, &mut at)
        && b.get_mut(&at).is_some_and(|o| {
            // (A root that went under another has no file of a level any more.)
            let place = std::mem::replace(&mut e.transform, o.transform);
            let file = std::mem::replace(&mut e.part, o.part);
            let same = e == *o;
            (e.transform, e.part) = (place, file);
            same
        });
    if let Some(list) = list_mut(a, above) {
        list.insert(i, e);
    }
    found
}

/// [`same_own`], whatever file of a level each is a root of: one that went
/// under a root of another file has none any more.
fn same_but_file(a: &mut Entity, b: &mut Entity) -> bool {
    let files = [std::mem::take(&mut a.part), std::mem::take(&mut b.part)];
    let same = same_own(a, b);
    [a.part, b.part] = files;
    same
}

/// The entities of `scene` that are `own` but for where they are and what they
/// hold.
fn like(scene: &mut Scene, own: &mut Entity) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    alike(&mut scene.entities, own, &mut Vec::new(), &mut out);
    out
}

fn alike(list: &mut [Entity], own: &mut Entity, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
    for (i, e) in list.iter_mut().enumerate() {
        path.push(i);
        if e.name == own.name {
            own.transform = e.transform;
            if same_but_file(e, own) {
                out.push(path.clone());
            }
        }
        alike(&mut e.children, own, path, out);
        path.pop();
    }
}

enum At<'a> {
    List(&'a mut Vec<Entity>),
    One(&'a mut Entity),
}

fn at<'a>(scene: &'a mut Scene, path: &[usize]) -> Option<At<'a>> {
    match path {
        [] => Some(At::List(&mut scene.entities)),
        p => scene.get_mut(p).map(At::One),
    }
}

fn lists(a: &mut [Entity], b: &mut [Entity], path: &mut Vec<usize>, out: &mut Vec<Edit>) {
    if a.len() == b.len() {
        for (i, (x, y)) in a.iter_mut().zip(b).enumerate() {
            path.push(i);
            entities(x, y, path, true, out);
            path.pop();
        }
        return;
    }
    let short = a.len().min(b.len());
    let head = (0..short).take_while(|&i| a[i] == b[i]).count();
    let same_end = |i: &usize| a[a.len() - 1 - i] == b[b.len() - 1 - i];
    let tail = (0..short - head).take_while(same_end).count();
    out.push(Edit::List {
        parent: path.clone(),
        at: head,
        take: a.len() - tail - head,
        put: b[head..b.len() - tail].to_vec(),
    });
}

fn entities(
    a: &mut Entity,
    b: &mut Entity,
    path: &mut Vec<usize>,
    whole: bool,
    out: &mut Vec<Edit>,
) {
    let (mut under_a, mut under_b) = (
        std::mem::take(&mut a.children),
        std::mem::take(&mut b.children),
    );
    if a != b {
        let was = std::mem::replace(&mut a.transform, b.transform);
        let moved = a == b;
        a.transform = was;
        out.push(if moved {
            Edit::Place(path.clone(), b.transform)
        } else {
            Edit::Own(path.clone(), Box::new(b.clone()))
        });
    }
    if whole && !(under_a.is_empty() && under_b.is_empty()) {
        lists(&mut under_a, &mut under_b, path, out);
    }
    a.children = under_a;
    b.children = under_b;
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::tally::compared;

    /// `path` of `from`, carried to what `edit` makes of it.
    fn carried(from: &Scene, path: &[usize], edit: impl FnOnce(&mut Scene)) -> Option<Vec<usize>> {
        let (mut from, mut to) = (from.clone(), from.clone());
        edit(&mut to);
        let patch = diff(&mut from, &mut to, &Places::everywhere());
        let (was, is) = (from.clone(), to.clone());
        let found = carry(&patch, &mut from, &mut to, path);
        assert!(from == was && to == is, "it only looks");
        let mut back = from.clone();
        let _ = patch.apply(&mut back);
        assert!(back == to);
        found
    }

    /// Two cars, each with an `eye` like the other's but for its place, and an
    /// `eye` of the scene's own.
    fn cameras() -> Scene {
        let eye = |x: f32| {
            let mut e = Entity::new("eye").at([x, 0.0, 0.0]);
            e.camera = Some(Default::default());
            e
        };
        let car = |name: &str, x: f32| {
            let mut e = Entity::new(name).at([x, 0.0, 0.0]);
            e.children = vec![Entity::new("wheel"), eye(x + 1.0)];
            e
        };
        let mut s = Scene::new("t");
        s.entities = vec![Entity::new("floor"), car("a", 4.0), car("b", 8.0), eye(0.0)];
        s
    }

    #[test]
    fn a_path_is_carried_through_the_edits_that_move_it() {
        let s = cameras();
        let go = |what: &str, path: &[usize], want: Option<&[usize]>, edit: fn(&mut Scene)| {
            assert_eq!(carried(&s, path, edit).as_deref(), want, "{what}");
        };
        go("nothing", &[1, 1], Some(&[1, 1]), |_| ());
        go("renamed", &[3], Some(&[3]), |s| {
            s.entities[3].name = "x".into()
        });
        go("moved", &[3], Some(&[3]), |s| {
            s.entities[3].transform.pos[0] = 9.0
        });
        go("all moved", &[1, 1], Some(&[1, 1]), |s| {
            s.entities
                .iter_mut()
                .for_each(|e| e.transform.pos[0] += 4.0)
        });
        go("its parent renamed", &[1, 1], Some(&[1, 1]), |s| {
            s.entities[1].name = "x".into()
        });
        // Others come and go.
        go("one before gone", &[3], Some(&[2]), |s| {
            drop(s.entities.remove(0))
        });
        go("one after gone", &[1, 1], Some(&[1, 1]), |s| {
            drop(s.entities.remove(2))
        });
        go("one put before", &[1, 1], Some(&[2, 1]), |s| {
            s.entities.insert(0, Entity::new("n"))
        });
        go("one put beside", &[1, 1], Some(&[1, 2]), |s| {
            s.entities[1].children.insert(0, Entity::new("n"))
        });
        let copy = |s: &mut Scene| s.entities.insert(2, s.entities[1].clone());
        go("a copy after it", &[1, 1], Some(&[1, 1]), copy);
        go("a copy of the other", &[2, 1], Some(&[3, 1]), copy);
        go(
            "another put before it, the list above edited",
            &[1, 1],
            Some(&[1, 2]),
            |s| {
                s.entities[0].name = "n".into();
                s.entities.push(Entity::new("m"));
                let mut other = s.entities[1].children[1].clone();
                other.transform.pos[0] = 7.0;
                s.entities[1].children.insert(1, other);
            },
        );
        // It goes elsewhere itself, or what holds it does.
        go("under another", &[3], Some(&[0, 0]), |s| {
            let e = s.entities.remove(3);
            s.entities[0].children.push(e)
        });
        // (It stays where it is in the world, so its own place is another.)
        go(
            "under another that is elsewhere",
            &[3],
            Some(&[1, 0]),
            |s| {
                let mut e = s.entities.remove(3);
                e.transform.pos[0] = -4.0;
                s.entities[1].children.insert(0, e)
            },
        );
        go("its parent under another", &[2, 1], Some(&[0, 0, 1]), |s| {
            let e = s.entities.remove(2);
            s.entities[0].children.push(e)
        });
        go("another under it", &[3], Some(&[2]), |s| {
            let e = s.entities.remove(0);
            s.entities[2].children.push(e)
        });
        // (Two at once: it has a place no other like it has.)
        let out = |s: &mut Scene| {
            let mut e = s.entities.remove(1);
            s.entities.push(e.children.remove(1))
        };
        go("taken out, its parent deleted", &[1, 1], Some(&[3]), out);
        let mut two = s.clone();
        two.entities[2].children[1].transform = two.entities[1].children[1].transform;
        assert_eq!(
            carried(&two, &[1, 1], out),
            None,
            "nor is it told by its place"
        );
        let mut only = s.clone();
        only.entities[1].children[1].name = "only".into();
        assert_eq!(carried(&only, &[1, 1], out), Some(vec![3]));
        go("another order", &[1, 1], Some(&[2, 1]), |s| {
            s.entities.swap(1, 2)
        });
        go("the first last", &[3], Some(&[2]), |s| {
            s.entities.rotate_left(1)
        });
        // Gone, with others like it that stay.
        go("deleted", &[3], None, |s| drop(s.entities.remove(3)));
        go("deleted in its parent", &[1, 1], None, |s| {
            drop(s.entities[1].children.remove(1))
        });
        go("deleted with its parent", &[1, 1], None, |s| {
            drop(s.entities.remove(1))
        });
        go("another in its place", &[3], None, |s| {
            s.entities[3] = Entity::new("z")
        });
        // Two edits at once: what came is not it, or cannot be known to be.
        go("another put elsewhere for it", &[3], None, |s| {
            s.entities.pop();
            s.entities[1].children.push(Entity::new("z"))
        });
        // (This one is: what came has the place that only it had.)
        let edited = |s: &mut Scene| {
            let e = s.entities.pop().unwrap();
            s.entities[1].children.push(e);
            s.entities[2].name = "x".into()
        };
        let what = "under another, and one beside that edited";
        go(what, &[3], Some(&[1, 2]), edited);
        // Two of one name side by side: in another order each keeps its own,
        // and the one left is not the one deleted.
        let mut twins = Scene::new("t");
        twins.entities = [0.0, 9.0]
            .map(|x| Entity::new("eye").at([x, 0.0, 0.0]))
            .into();
        assert_eq!(
            carried(&twins, &[0], |s| s.entities.swap(0, 1)),
            Some(vec![1])
        );
        assert_eq!(carried(&twins, &[0], |s| drop(s.entities.remove(0))), None);
        assert_eq!(
            carried(&twins, &[1], |s| drop(s.entities.remove(0))),
            Some(vec![0])
        );
        // Moved together by as much as there is between them, nothing tells
        // the first from the second: it is let go, not passed on.
        let both = |s: &mut Scene| {
            s.entities
                .iter_mut()
                .for_each(|e| e.transform.pos[0] += 9.0)
        };
        assert_eq!(carried(&twins, &[0], both), None);
        assert_eq!(carried(&twins, &[1], both), Some(vec![1]));
    }

    /// A car and its copies have a camera each, in one place in them. The view
    /// through one of them stays there whatever is done around it.
    #[test]
    fn a_camera_of_copies_is_known_by_what_holds_it() {
        let at = |name: &str, x: f32| Entity::new(name).at([x, 0.0, 0.0]);
        let mut s = Scene::new("t");
        s.entities = vec![at("floor", 0.0), at("rig", 7.0), at("lamp", 0.0)];
        for (name, x) in [("car", 4.0), ("car-2", 8.0)] {
            let mut car = at(name, x);
            car.children = vec![at("wheel", 0.0), at("eye", 1.0), at("wheel-2", 2.0)];
            s.entities.push(car);
        }
        let go = |what: &str, want: &[usize], edit: &dyn Fn(&mut Scene)| {
            assert_eq!(carried(&s, &[3, 1], edit).as_deref(), Some(want), "{what}");
            // The way back, too.
            let mut to = s.clone();
            edit(&mut to);
            let back = carried(&to, want, |t| *t = s.clone());
            assert_eq!(back, Some(vec![3, 1]), "{what}, undone");
        };
        let children = |s: &mut Scene, f: fn(&mut Vec<Entity>)| f(&mut s.entities[3].children);
        go("one more in it", &[3, 1], &|s| {
            children(s, |c| c.push(Entity::new("new")))
        });
        go("one more before it", &[3, 2], &|s| {
            children(s, |c| c.insert(0, Entity::new("new")))
        });
        go("a copy beside it", &[3, 2], &|s| {
            children(s, |c| c.insert(1, Entity::new("wheel-3")))
        });
        go("the wheel deleted", &[3, 0], &|s| {
            children(s, |c| drop(c.remove(0)))
        });
        let wheels = [vec![3, 0], vec![4, 0]];
        go("a wheel of each deleted", &[3, 0], &|s| {
            drop(s.take(&wheels))
        });
        go("a wheel of each dragged out", &[3, 0], &|s| {
            assert!(s.move_to(&wheels, None, 9).is_some())
        });
        go("two dragged into its car", &[1, 1], &|s| {
            let some = [vec![0], vec![2]];
            assert!(s.move_to(&some, Some(&[3]), 9).is_some())
        });
        go("both cars dragged", &[1, 0, 1], &|s| {
            let some = [vec![3], vec![4]];
            assert!(s.move_to(&some, Some(&[1]), 0).is_some())
        });
        go("two rows in another order", &[1, 1], &|s| {
            let some = [vec![0], vec![1]];
            assert!(s.move_to(&some, None, 9).is_some())
        });
    }

    /// What holds it is known, and one like it came there, or left.
    #[test]
    fn a_camera_among_those_that_came_or_left_is_let_go() {
        let at = |name: &str, x: f32| Entity::new(name).at([x, 0.0, 0.0]);
        let with = |name: &str, x: f32, children: Vec<Entity>| {
            let mut e = at(name, x);
            e.children = children;
            e
        };
        // Its mount goes to the other car, and the eye beside goes in the mount
        // that is left: there is one as this was, and it is not this.
        let mount = |children| with("mount", 0.0, children);
        let full = mount(vec![at("eye", 1.0), at("bolt", 0.0)]);
        let rest = vec![full, at("eye", 1.0), mount(vec![at("bolt", 0.0)])];
        let mut s = Scene::new("t");
        s.entities = vec![at("car", 4.0), with("car-2", 8.0, rest)];
        let both = |s: &mut Scene| {
            assert!(s.move_to(&[vec![1, 0]], Some(&[0]), 0).is_some());
            assert!(s.move_to(&[vec![1, 0]], Some(&[1, 1]), 0).is_some());
        };
        assert_eq!(carried(&s, &[1, 0, 0], both), None);
        // The other car's comes beside it, as it is in all: this is the first.
        let car = |name, x| with(name, x, vec![at("wheel", 0.0), at("eye", 1.0)]);
        s.entities = vec![car("car", 4.0), car("car-2", 8.0), at("rig", 0.0)];
        let into = |s: &mut Scene| {
            let some = [vec![1, 1], vec![2]];
            assert!(s.move_to(&some, Some(&[0]), 2).is_some())
        };
        assert_eq!(carried(&s, &[0, 1], into), Some(vec![0, 1]));
    }

    /// A root of another file of the level that goes under one of this one is
    /// in its file from then on: the same camera, also beside a copy of it.
    #[test]
    fn a_camera_that_changes_file_is_the_same() {
        let of = |name: &str, x: f32, part| {
            let mut e = Entity::new(name).at([x, 0.0, 0.0]);
            e.part = part;
            e
        };
        for copies in [1, 2] {
            let mut s = Scene::new("t");
            s.entities = vec![of("car", 4.0, 0)];
            s.entities.extend((0..copies).map(|_| of("eye", 1.0, 1)));
            let under = |s: &mut Scene| {
                assert!(s.move_to(&[vec![1]], Some(&[0]), 0).is_some());
                // (Where it was in the world.)
                s.entities[0].children[0].transform.pos[0] = -3.0;
                assert_eq!(s.entities[0].children[0].part, 0);
            };
            // (Of two equal in all, nobody can tell which went.)
            let there = (copies == 1).then(|| vec![0, 0]);
            assert_eq!(carried(&s, &[1], under), there);
            if copies == 2 {
                s.entities[2].transform.pos[0] = 7.0;
                assert_eq!(carried(&s, &[1], under), Some(vec![0, 0]));
                assert_eq!(carried(&s, &[2], under), Some(vec![1]));
            }
        }
    }

    /// Rows alike in another order are edits of each, and a camera is not the
    /// one that came to its place.
    #[test]
    fn rows_alike_that_change_places_are_told_by_them() {
        let at = |x: f32| Entity::new("eye").at([x, 0.0, 0.0]);
        let mut s = Scene::new("t");
        s.entities = [0.0, 9.0, 18.0, 5.0].map(at).into();
        let first = |s: &mut Scene| assert!(s.move_to(&[vec![0], vec![1]], None, 4).is_some());
        for (i, want) in [2, 3, 0, 1].into_iter().enumerate() {
            assert_eq!(carried(&s, &[i], first), Some(vec![want]));
        }
        // One has a place that none had: more was done than to move them, and
        // the one with this one's place may be another.
        s.entities.insert(0, Entity::new("car"));
        let more = |s: &mut Scene| {
            let some = [vec![2], vec![4]];
            assert!(s.move_to(&some, Some(&[0]), 0).is_some());
            s.entities[0].children[0].transform.pos[0] = 3.0;
            s.entities[1].transform.pos[0] = 9.0;
        };
        assert_eq!(carried(&s, &[2], more), None);
    }

    /// It could be one of several: it is let go, not passed on.
    #[test]
    fn a_path_that_may_be_another_entity_is_let_go() {
        use crate::ops::{AlignTo, align};
        let at = |name: &str, x: f32| Entity::new(name).at([x, 0.0, 0.0]);
        let mut s = Scene::new("t");
        let names = [("crate", 5.0), ("eye", 0.0), ("eye", 9.0), ("car", 20.0)];
        s.entities = names.map(|(name, x)| at(name, x)).into();
        s.entities[3].children.push(at("eye", 0.0));
        // Put where another like it is, with one more like them elsewhere.
        let least = |s: &mut Scene| assert_eq!(align(s, &[vec![1], vec![2]], 0, AlignTo::Min), 2);
        assert_eq!(carried(&s, &[2], least), Some(vec![2]));
        let least = |s: &mut Scene| {
            let all = [vec![0], vec![2], vec![4]];
            assert_eq!(align(s, &all, 0, AlignTo::Min), 3);
        };
        s.entities.push(at("lamp", 0.0));
        assert_eq!(carried(&s, &[2], least), None);
        // Two equal in all there is, and one of them put elsewhere or gone.
        s.entities[2] = s.entities[1].clone();
        for i in [1, 2] {
            let under = |s: &mut Scene| drop(s.reparent(&[i], Some(&[3])));
            assert_eq!(carried(&s, &[1], under), None);
            assert_eq!(carried(&s, &[2], under), None);
            assert_eq!(carried(&s, &[1], |s| drop(s.remove(&[i]))), None);
        }
        // Several rows dragged at once keep their places in what holds them:
        // each is known by its own, or by what holds it.
        let car = |name: &str, x: f32, eye: f32| {
            let mut e = at(name, x);
            e.children.push(at("eye", eye));
            e
        };
        let mut s = Scene::new("t");
        s.entities = vec![car("a", 4.0, 1.0), car("b", 8.0, 1.0), at("eye", 0.0)];
        s.entities
            .extend([at("rig", 20.0), at("eye", 9.0), at("lamp", 0.0)]);
        let into = |some: &'static [usize]| {
            move |s: &mut Scene| {
                let some: Vec<_> = some.iter().map(|i| vec![*i]).collect();
                assert!(s.move_to(&some, Some(&[3]), 0).is_some());
            }
        };
        assert_eq!(carried(&s, &[2], into(&[2, 4, 5])), Some(vec![2, 0]));
        assert_eq!(carried(&s, &[4], into(&[2, 4, 5])), Some(vec![2, 1]));
        assert_eq!(carried(&s, &[1, 0], into(&[2, 4, 5])), Some(vec![1, 0]));
        assert_eq!(carried(&s, &[1, 0], into(&[0, 1])), Some(vec![1, 1, 0]));
        // Nothing tells one from the other: of two cars alike, or of two eyes.
        s.entities[0].name = "b".into();
        s.entities[0].transform.pos[0] = 8.0;
        assert_eq!(carried(&s, &[1, 0], into(&[0, 1])), None);
        s.entities[4].transform.pos[0] = 0.0;
        assert_eq!(carried(&s, &[4], into(&[2, 4])), None);
        // Under one equal to it: it came out, or what holds both did.
        let mut s = Scene::new("t");
        s.entities.push(at("eye", 9.0));
        s.entities[0].children.push(at("eye", 9.0));
        s.entities[0].children[0].children.push(at("eye", 9.0));
        let out = |s: &mut Scene| drop(s.reparent(&[0, 0, 0], None));
        assert_eq!(carried(&s, &[0, 0, 0], out), None);
    }

    /// The mark of each entity of `list` taken away, or put where there is none.
    fn mark(list: &mut [Entity], next: &mut Option<u32>) {
        for e in list {
            match next {
                None => e.tags.clear(),
                Some(_) if !e.tags.is_empty() => {}
                Some(n) => {
                    *n += 1;
                    e.tags.push(n.to_string());
                }
            }
            mark(&mut e.children, next);
        }
    }

    /// One edit of the editor's, or its undo, on a small tree made to have many
    /// alike, even two equal in all there is: what is carried to is the entity,
    /// or nothing. Each has a mark the search does not see. (One equal to it in
    /// all, in the same place of the world, is as good: so is its picture.)
    #[test]
    fn a_path_is_never_carried_to_another_entity() {
        use crate::ops::{self, AlignTo};
        use trino_scene::{Library, clip::Refs};
        let lib = Library::default();
        let mut dice = 7u64;
        let mut roll = move |n: usize| {
            dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(9);
            (dice >> 33) as usize % n
        };
        let paths = |s: &Scene| {
            let mut out = Vec::new();
            s.walk(|p, _| out.push(p.to_vec()));
            out
        };
        let (mut moved, mut let_go, mut lost) = (0, 0, 0);
        for _ in 0..100_000 {
            let (mut s, mut marks) = (Scene::new("t"), Some(0));
            for _ in 0..3 + roll(6) {
                let name = ["eye", "eye", "eye", "car", "lamp"][roll(5)];
                let e = Entity::new(name).at([[0.0, 0.0, 9.0, 18.0, 5.0][roll(5)], 0.0, 0.0]);
                let all = paths(&s);
                let list = match all.get(roll(2 * all.len() + 1)) {
                    Some(under) => &mut s.get_mut(under).unwrap().children,
                    None => &mut s.entities,
                };
                list.insert(roll(list.len() + 1), e);
            }
            mark(&mut s.entities, &mut marks);
            let mut to = s.clone();
            let all = paths(&to);
            let mut some: Vec<_> = (0..1 + roll(3))
                .map(|_| all[roll(all.len())].clone())
                .collect();
            some.sort();
            some.dedup();
            let (one, other) = (&all[roll(all.len())], &all[roll(all.len())]);
            let under = (roll(3) > 0).then_some(&other[..]);
            let mut each = |f: fn(&mut Entity)| some.iter().for_each(|p| f(to.get_mut(p).unwrap()));
            match roll(11) {
                0 => drop(to.take(&some)),
                1 => {
                    for p in some.iter().rev() {
                        for p in ops::array(&mut to, p, 1, [1.0, 0.0, 0.0], Refs::Scene, &lib) {
                            mark(std::slice::from_mut(to.get_mut(&p).unwrap()), &mut None);
                        }
                    }
                }
                2 => {
                    let mut copy = to.get(one).unwrap().clone();
                    mark(std::slice::from_mut(&mut copy), &mut None);
                    to.insert(under, copy);
                }
                3 => drop(ops::align(&mut to, &some, 0, AlignTo::Min)),
                4 => drop(ops::distribute(&mut to, &some, 0)),
                5 => each(|e| e.transform.pos[0] += 9.0),
                6 => each(|e| e.visible ^= true),
                7 => to.get_mut(one).unwrap().name = ["eye", "x"][roll(2)].into(),
                8 => {
                    let list = to.siblings_mut(one).unwrap();
                    let (i, last) = (roll(list.len()), list.len() - 1);
                    list.swap(i, (i + 1).min(last));
                }
                9 => drop(to.move_to(&some, under, roll(4))),
                _ => drop(to.reparent(one, under)),
            }
            mark(&mut to.entities, &mut marks);
            if roll(3) == 0 {
                std::mem::swap(&mut s, &mut to);
            }
            let all = paths(&s);
            if all.is_empty() {
                continue;
            }
            let path = &all[roll(all.len())];
            let is = |p: &Vec<usize>| to.get(p).unwrap().tags == s.get(path).unwrap().tags;
            let truth = paths(&to).into_iter().find(is);
            let [mut from, mut then] = [s.clone(), to.clone()];
            mark(&mut from.entities, &mut None);
            mark(&mut then.entities, &mut None);
            let found = carried(&from, path, |s| *s = then.clone());
            let Some(at) = &found else {
                *[&mut lost, &mut let_go][truth.is_some() as usize] += 1;
                continue;
            };
            moved += (at != path) as u32;
            let picture = |s: &Scene, p: &[usize]| {
                let own = own_of(&mut s.get(p).unwrap().clone());
                (own, ops::world_matrix(s, p))
            };
            let want = match &truth {
                Some(p) => picture(&then, p),
                None => picture(&from, path),
            };
            assert!(
                truth == found || want == picture(&then, at),
                "{path:?} to {truth:?}, not {at:?}: {from:?} {then:?}"
            );
        }
        // (Many are let go: eyes alike, of three rows moved at once.)
        let seen = moved > 9000 && lost > 3000 && let_go < 6000;
        assert!(seen, "{moved} moved, {lost} lost, {let_go} let go");
    }

    #[test]
    fn a_noted_value_has_another_revision_after_a_write_only() {
        let mut names = Noted::new(vec!["a"]);
        let rev = names.rev();
        assert_eq!(names.len(), 1);
        assert_eq!(names.rev(), rev);
        names.push("b");
        assert_ne!(names.rev(), rev);
        assert_ne!(names.rev(), Noted::new(names.clone()).rev());
        // What a thread was given stays as it was.
        let given = names.shared();
        assert!(std::ptr::eq(&*given, &*names), "no copy");
        names.push("c");
        assert_eq!((given.len(), names.len()), (2, 3));
    }

    fn scene() -> Scene {
        let mut s = Scene::new("t");
        for i in 0..6 {
            let mut e = Entity::new(format!("e{i}"));
            for j in 0..i {
                e.children.push(Entity::new(format!("e{i}-{j}")));
            }
            s.entities.push(e);
        }
        s
    }

    /// `edit` on a scene: the patch gives the same scene, its reverse the
    /// first one, and it holds `kinds`.
    fn both_ways(edit: impl Fn(&mut Tracked), kinds: &str) {
        let first = scene();
        let mut now = Tracked::new(first.clone());
        edit(&mut now);
        let wanted = now.clone();
        let (places, now) = now.take_touched();
        let mut from = first.clone();
        let patch = diff(&mut from, now, &places);
        assert_eq!((&from, &*now), (&first, &wanted), "diff changes neither");
        let kind = |e: &Edit| match e {
            Edit::Head(_) => 'h',
            Edit::Place(..) => 'p',
            Edit::Own(..) => 'o',
            Edit::List { .. } => 'l',
        };
        assert_eq!(patch.0.iter().map(kind).collect::<String>(), kinds);
        let back = patch.apply(&mut from);
        assert_eq!(from, wanted);
        let again = back.apply(&mut from);
        assert_eq!(from, first);
        let _ = again.apply(&mut from);
        assert_eq!(from, wanted);
    }

    /// The list of a level's files is the scene's own: a change of it alone is
    /// a difference, a step and part of the copy kept after an edit of what is
    /// no entity.
    #[test]
    fn the_list_of_parts_is_compared_and_copied() {
        let mut was = scene();
        let mut now = was.clone();
        now.parts.push("north".into());
        let mut places = Places {
            head: true,
            ..Default::default()
        };
        let found = places.clone().difference(&mut was, &mut now);
        assert_eq!(found, Some(Difference::Head));
        let step = diff(&mut was, &mut now, &places);
        let copy = copied(&now, &places, now.entities.len()).unwrap();
        for patch in [step, copy] {
            let mut to = was.clone();
            let _ = patch.apply(&mut to);
            assert_eq!(to.parts, ["north"]);
        }
        assert_eq!(places.difference(&mut was.clone(), &mut was), None);
    }

    #[test]
    fn a_patch_and_its_reverse() {
        both_ways(|_| (), "");
        both_ways(|s| assert!(s.get_mut(&[2]).is_some()), "");
        both_ways(|s| s.get_mut(&[5]).unwrap().transform.pos[0] = 2.0, "p");
        both_ways(|s| s.get_mut(&[5, 3]).unwrap().name = "x".into(), "o");
        both_ways(|s| s.environment_mut().clear = [1, 2, 3], "h");
        both_ways(|s| s.name = "other".into(), "h");
        both_ways(|s| drop(s.entities.remove(2)), "l");
        both_ways(|s| s.entities.insert(0, Entity::new("new")), "l");
        both_ways(|s| s.entities.clear(), "l");
        both_ways(|s| s.entities.swap(1, 4), "olol");
        // An entity and one under it, both noted; a child that goes with it.
        both_ways(
            |s| {
                s.get_mut(&[4, 1]).unwrap().visible = false;
                s.get_mut(&[4]).unwrap().transform.pos[1] = 3.0;
                s.get_mut(&[3]).unwrap().children.pop();
                s.get_mut(&[5, 4]).unwrap().tags.push("a".into());
            },
            "lpoo",
        );
        // A move into another parent, by whoever holds the whole scene.
        both_ways(|s| drop(s.reparent(&[5, 0], Some(&[0]))), "ll");
    }

    /// Moving a parent keeps its children out of the step.
    #[test]
    fn a_moved_parent_is_one_small_edit() {
        let (mut a, mut b) = (scene(), scene());
        b.entities[5].transform.pos[2] = 1.0;
        let p = diff(&mut a, &mut b, &Places::everywhere());
        assert!(matches!(&p.0[..], [Edit::Place(path, _)] if path[..] == [5]));
    }

    #[test]
    fn places_drop_what_turned_out_equal() {
        let (mut a, mut b) = (scene(), Tracked::new(scene()));
        b.get_mut(&[1]).unwrap().visible = false;
        let _ = b.get_mut(&[0]);
        let _ = b.get_mut(&[2]);
        b.environment_mut();
        let (mut p, b) = b.take_touched();
        let at = Some(Difference::Own(vec![1]));
        assert_eq!(p.difference(&mut a, b), at);
        // (What comes after the first is not looked at.)
        let left = BTreeMap::from([(vec![1], true), (vec![2], true)]);
        assert_eq!((p.head, &p.paths), (false, &left));
        b.entities[1].visible = true;
        assert_eq!(p.difference(&mut a, b), None);
        assert!(p.is_empty());
        assert_eq!(Places::everywhere().difference(&mut a, &mut scene()), None);
    }

    /// A difference is found wherever it is, holds while it is there, and is
    /// one entity's work to ask about again, whatever the scene has.
    #[test]
    fn a_difference_is_kept_and_asked_about_again() {
        let find = |edit: &dyn Fn(&mut Scene)| {
            let (mut a, mut b) = (scene(), scene());
            edit(&mut b);
            let found = Places::everywhere().difference(&mut a, &mut b);
            if let Some(d) = &found {
                let from = compared();
                assert!(d.holds(&mut a, &mut b) && d.holds(&mut b, &mut a));
                assert!(compared() - from <= 2, "{d:?}");
                assert!(!d.holds(&mut a, &mut scene()), "{d:?}");
            }
            assert_eq!(a, scene(), "asking changes neither");
            found
        };
        use Difference::{Head, Own, Shape};
        assert_eq!(find(&|_| ()), None);
        assert_eq!(find(&|s| s.name = "other".into()), Some(Head));
        let own = |s: &mut Scene| s.entities[4].children[3].visible = false;
        assert_eq!(find(&own), Some(Own(vec![4, 3])));
        let more = |s: &mut Scene| s.entities[4].children.push(Entity::new("x"));
        assert_eq!(find(&more), Some(Shape(vec![4])));
        assert_eq!(find(&|s| drop(s.entities.remove(1))), Some(Shape(vec![])));
        assert_eq!(find(&|s| s.entities.swap(1, 4)), Some(Own(vec![1])));
        // An entity only one of them has, looked at by its path.
        let (mut a, mut b) = (scene(), scene());
        b.entities.pop();
        let mut p = Places::default();
        p.add(&[5, 2], true);
        let d = p.difference(&mut a, &mut b);
        assert_eq!(d, Some(Shape(vec![5, 2])));
        assert!(d.unwrap().holds(&mut a, &mut b));
    }

    /// An entity handed out without its children takes none.
    #[test]
    #[should_panic(expected = "children given to an entity without")]
    fn children_are_not_given_to_an_entity_handed_out_alone() {
        let mut s = Tracked::new(scene());
        let mut own = s.own(&[5]).unwrap();
        own.children.push(Entity::new("lost"));
    }

    /// An entity asked for without its children: only it is compared, nothing
    /// is noted when it did not change, and its children stay its own.
    #[test]
    fn an_entity_can_be_changed_without_its_children() {
        let mut s = Tracked::new(scene());
        let from = compared();
        {
            let mut own = s.own(&[5]).unwrap();
            assert!(own.children.is_empty());
            let was = own.transform;
            own.transform.pos[0] = 9.0;
            own.transform = was;
        }
        assert!(s.touched().is_empty() && compared() - from == 1);
        assert_eq!(s, scene());
        let from = compared();
        s.own(&[5]).unwrap().tags.push("a".into());
        let (places, now) = s.take_touched();
        assert_eq!(places.paths, BTreeMap::from([(vec![5], false)]));
        assert_eq!(now.entities[5].children.len(), 5);
        let patch = diff(&mut scene(), now, &places);
        assert!(matches!(&patch.0[..], [Edit::Own(p, _)] if p[..] == [5]));
        assert!(compared() - from <= 3);
        // The thread's copy of it has no children either: they stay.
        let copy = copied(now, &places, 21).unwrap();
        assert!(matches!(&copy.0[..], [Edit::Own(_, e)] if e.children.is_empty()));
        let mut other = scene();
        let _ = copy.apply(&mut other);
        assert_eq!(&other, now);
        // One under it that changed as well is still looked at.
        let mut both = places.clone();
        both.add(&[5, 1], true);
        now.entities[5].children[1].visible = false;
        assert_eq!(diff(&mut scene(), now, &both).0.len(), 2);
        assert_eq!(both.entities(), Some(vec![&[5][..]]));
        assert!(s.own(&[9]).is_none());
    }
}
