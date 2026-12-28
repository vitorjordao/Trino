//! What changed in a scene, without comparing all of it (issue #329).
//!
//! [`Tracked`] is a [`Scene`] that notes what it hands out for writing: one
//! entity by its path ([`Tracked::get_mut`]), what is not an entity
//! ([`Tracked::head_mut`]), or, through `DerefMut`, everything. Handing out
//! is not changing (the Inspector asks for its entity on every frame):
//! [`diff`] compares what was noted, and only that, and gives a [`Patch`]:
//! the smallest edits that turn one scene into another. Applying a patch
//! gives the one that takes it back, which is what an undo step holds.

use std::collections::BTreeSet;
use std::ops::{Deref, DerefMut};

use trino_scene::{Entity, Environment, Scene, Transform};

/// A number no other content of anything has.
pub fn new_rev() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// A value with a revision: another one after it was handed out for writing,
/// whoever took it and whatever they did. What is made from the value keeps
/// the revision to know when to be made again, so a panel that shows it on
/// every frame reads it, and asks to write only when it has a change.
#[derive(Debug)]
pub struct Noted<T> {
    value: T,
    rev: u64,
}

impl<T> Noted<T> {
    pub fn new(value: T) -> Noted<T> {
        Noted {
            value,
            rev: new_rev(),
        }
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }
}

impl<T> Deref for Noted<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Noted<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.rev = new_rev();
        &mut self.value
    }
}

/// Where two scenes may differ. Outside of it they are equal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    /// The scene's own fields: name, groups, environment.
    head: bool,
    /// Entities with all they contain; the empty path is all of them.
    paths: BTreeSet<Vec<usize>>,
}

impl Places {
    pub fn everywhere() -> Places {
        Places {
            head: true,
            paths: BTreeSet::from([Vec::new()]),
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.head && self.paths.is_empty()
    }

    fn add(&mut self, path: &[usize]) {
        if !self.paths.contains(path) {
            self.paths.insert(path.to_vec());
        }
    }

    pub fn merge(&mut self, other: &Places) {
        self.head |= other.head;
        for p in &other.paths {
            self.add(p);
        }
    }

    /// Is something of the scene's own in it, which no entity has?
    pub fn head(&self) -> bool {
        self.head
    }

    /// The entities with a change, when it is not any of them.
    pub fn entities(&self) -> Option<Vec<&[usize]>> {
        let whole = self.paths.first().is_some_and(|p| p.is_empty());
        (!whole).then(|| self.tops())
    }

    /// Can the roots be the same ones in another order, of two scenes that
    /// differ in each of these places?
    pub fn may_be_order(&self) -> bool {
        let Some(paths) = self.entities().filter(|_| !self.head) else {
            return !self.head;
        };
        // (One moves another. And an edit, of one, asks for no more.)
        paths.len() > 1 && paths.iter().all(|p| p.len() == 1)
    }

    /// Is it worth going to each of its entities, in a scene of `entities`?
    /// (Many, each on its own, take longer than all together.)
    pub fn few(&self, entities: usize) -> bool {
        self.paths.len() <= entities / 4
    }

    /// The paths with no other of them above.
    fn tops(&self) -> Vec<&[usize]> {
        let mut tops: Vec<&[usize]> = Vec::new();
        for p in &self.paths {
            // (In order: what is under a path comes right after it.)
            if !tops.last().is_some_and(|t| p.starts_with(t)) {
                tops.push(p);
            }
        }
        tops
    }

    /// Do the two differ here? Places where they turn out equal are dropped.
    pub fn differ(&mut self, a: &Scene, b: &Scene) -> bool {
        self.head = self.head && !same_head(a, b);
        self.paths.retain(|p| match p.as_slice() {
            [] => {
                #[cfg(test)]
                tests::compared(crate::doc::count(&a.entities));
                a.entities != b.entities
            }
            p => {
                #[cfg(test)]
                tests::compared(a.get(p).map_or(0, |e| 1 + crate::doc::count(&e.children)));
                a.get(p) != b.get(p)
            }
        });
        !self.is_empty()
    }
}

/// Are the two equal, but for their entities?
pub fn same_head(a: &Scene, b: &Scene) -> bool {
    // Every field but the entities: a new one does not compile until it is
    // here.
    let Scene {
        version,
        name,
        requires,
        environment,
        parts,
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
}

impl Tracked {
    pub fn new(scene: Scene) -> Tracked {
        Tracked {
            scene,
            touched: Places::default(),
        }
    }

    /// The entity at `path`, to change: only it is looked at afterwards.
    /// (`Scene::get_mut`, noted.)
    pub fn get_mut(&mut self, path: &[usize]) -> Option<&mut Entity> {
        let e = self.scene.get_mut(path)?;
        self.touched.add(path);
        Some(e)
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
                Edit::Place(p, _) | Edit::Own(p, _) => places.add(p),
                Edit::List { parent, .. } => places.add(parent),
            }
        }
        places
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
    let paths = places.entities().filter(|_| places.few(entities))?;
    let mut out = Vec::with_capacity(paths.len() + 1);
    if places.head {
        out.push(Edit::Head(Box::new(Scene {
            entities: Vec::new(),
            name: to.name.clone(),
            requires: to.requires.clone(),
            environment: to.environment.clone(),
            version: to.version,
            parts: to.parts.clone(),
        })));
    }
    for path in paths {
        let (&at, parent) = path.split_last()?;
        out.push(Edit::List {
            parent: parent.to_vec(),
            at,
            take: 1,
            put: vec![to.get(path)?.clone()],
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
    for path in places.tops() {
        let mut path = path.to_vec();
        match (list_or_entity(from, &path), list_or_entity(to, &path)) {
            (Some(At::List(a)), Some(At::List(b))) => lists(a, b, &mut path, &mut out),
            (Some(At::One(a)), Some(At::One(b))) => entities(a, b, &mut path, &mut out),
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

enum At<'a> {
    List(&'a mut Vec<Entity>),
    One(&'a mut Entity),
}

fn list_or_entity<'a>(scene: &'a mut Scene, path: &[usize]) -> Option<At<'a>> {
    match path {
        [] => Some(At::List(&mut scene.entities)),
        p => scene.get_mut(p).map(At::One),
    }
}

fn lists(a: &mut [Entity], b: &mut [Entity], path: &mut Vec<usize>, out: &mut Vec<Edit>) {
    if a.len() == b.len() {
        for (i, (x, y)) in a.iter_mut().zip(b).enumerate() {
            path.push(i);
            entities(x, y, path, out);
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

fn entities(a: &mut Entity, b: &mut Entity, path: &mut Vec<usize>, out: &mut Vec<Edit>) {
    #[cfg(test)]
    tests::compared(1);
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
    if !(under_a.is_empty() && under_b.is_empty()) {
        lists(&mut under_a, &mut under_b, path, out);
    }
    a.children = under_a;
    b.children = under_b;
}

#[cfg(test)]
pub mod tests {
    use super::*;

    thread_local! {
        /// The entities compared so far on this thread: the work of finding
        /// what changed.
        pub static COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub fn compared(n: usize) {
        COMPARED.with(|c| c.set(c.get() + n));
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
        let (a, mut b) = (scene(), Tracked::new(scene()));
        b.get_mut(&[1]).unwrap().visible = false;
        let _ = b.get_mut(&[2]);
        b.environment_mut();
        let mut p = b.touched().clone();
        assert!(p.differ(&a, &b));
        assert_eq!(p.paths, BTreeSet::from([vec![1]]));
        assert!(!p.head);
        assert!(!Places::everywhere().differ(&a, &scene()));
    }
}
