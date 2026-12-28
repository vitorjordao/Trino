//! What changed in a scene, without comparing all of it (issue #329).
//!
//! [`Tracked`] is a [`Scene`] that notes what it hands out for writing: one
//! entity by its path ([`Tracked::get_mut`]), one but for its children
//! ([`Tracked::own`]), what is not an entity ([`Tracked::environment_mut`]),
//! or, through `DerefMut`, everything. Handing out is not changing:
//! [`diff`] compares what was noted, and only that, and gives a [`Patch`]:
//! the smallest edits that turn one scene into another. Applying a patch
//! gives the one that takes it back, which is what an undo step holds.

use std::collections::BTreeMap;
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

fn same_head(a: &Scene, b: &Scene) -> bool {
    // Every field but the entities: a new one does not compile until it is
    // here.
    let Scene {
        version,
        name,
        requires,
        environment,
        entities: _,
    } = a;
    *version == b.version
        && *name == b.name
        && *requires == b.requires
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
