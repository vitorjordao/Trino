//! An instance in the place of an entity that is almost its prefab (issue
//! #334, ADR 0103 §4), the differences kept as overrides.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use trino_core::{Mat34, VisVolume};

use crate::changes::{
    Change, below, child_path, each_ref, first_places, fitting, is_relative, nameable,
    own_differences, pairs, relative,
};
use crate::platform::{on, once};
use crate::prefab::{Override, PrefabInstance};
use crate::resolve::name_matches;
use crate::{
    Entity, Library, Scene, Target, Transform, Variant, VisComponent, authored, resolve_for,
};

/// What putting an instance in an entity's place does
/// ([`Library::replace_with`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Replaced {
    /// The entity's name path.
    pub entity: String,
    /// What the instance changes in the prefab to be what the entity was.
    pub changes: Vec<Change>,
    /// What an instance can not have of its own (the prefab's is there now),
    /// what the entity, an instance already, said that changed nothing, and
    /// the portals that join other cells now.
    pub lost: Vec<String>,
}

/// An entity that becomes an instance.
struct Moved {
    path: Vec<usize>,
    /// It was an instance already: its prefab's root.
    was: Option<String>,
    /// What the instance is to be, and what of it was lost before.
    tree: Entity,
    lost: Vec<String>,
    /// The children that stay the entity's own.
    stay: BTreeSet<String>,
}

/// Where the names in a scene lead when some of its entities are instances of
/// a prefab with the root `root`.
struct Names<'a> {
    root: &'a str,
    /// Name path -> the entities that move.
    moved: BTreeMap<String, Vec<Moved>>,
    /// Name path -> the root of its prefab when it is an instance, for each
    /// of the others.
    others: HashMap<String, Vec<Option<&'a str>>>,
}

/// A portal looks for a cell by its name, and takes the first one drawn that
/// has it: what it was written -> what to write.
type Doors = HashMap<String, String>;

/// The cells a scene draws on one platform, in the order a portal looks for
/// them, and the portals, each with its place and the two it joins.
struct Rooms {
    on: Target,
    cells: Vec<(String, Mat34, VisVolume)>,
    portals: HashMap<String, Vec<Door>>,
    /// The names in the portals drawn there.
    asked: BTreeSet<String>,
}

type Door = (Mat34, Option<[usize; 2]>);

impl Library {
    /// Put an instance of the prefab `logical` in the place of each entity at
    /// `paths` (one below another goes with it), where it is and with its
    /// name. With `keep`, what is different in the entity becomes the
    /// instance's overrides; without, the prefab is taken as it is, and the
    /// answer's `changes` are what that loses. References from the rest of
    /// the scene to what moved, and portals to a cell in it, follow it.
    ///
    /// On a copy of the scene it is the report of what would change.
    pub fn replace_with(
        &self,
        scene: &mut Scene,
        paths: &[Vec<usize>],
        logical: &str,
        keep: bool,
    ) -> Result<Vec<Replaced>, String> {
        if let Some(why) = self.broken(logical) {
            return Err(format!("prefab `{logical}`: {why}"));
        }
        let prefab = self.prefabs.get(logical);
        let root = &prefab
            .ok_or_else(|| format!("unknown prefab `{logical}`"))?
            .root;
        // First where everything goes, then every name in the scene, once,
        // and only then what is there.
        let names = self.names(scene, paths, root)?;
        let mut has_portals = false;
        self.each_drawn(scene, &mut |e| has_portals |= cells_of(e).is_some());
        if !has_portals {
            return self.put(scene, paths, &names, logical, keep, &Doors::new());
        }
        // Which cell a portal finds depends on the order of all of them, and
        // that on what goes where: try, look, and give a longer name to those
        // that would lead to another one. A platform may leave some out, and
        // the name is one for all of them.
        let targets = self.apart(scene);
        let before = Rooms::of(scene, self, targets);
        let written = names.written(scene);
        let mut doors = Doors::new();
        loop {
            let mut after = scene.clone();
            let mut done = self.put(&mut after, paths, &names, logical, keep, &doors)?;
            let now = Rooms::of(&after, self, targets);
            let more = names.astray(&written, &doors, &before, &now);
            if more.is_empty() {
                names.say(&before, &now, &mut done);
                *scene = after;
                return Ok(done);
            }
            doors.extend(more);
        }
    }

    /// `f` with every entity of `scene` and of the prefabs.
    fn each_drawn(&self, scene: &Scene, f: &mut dyn FnMut(&Entity)) {
        let prefabs = self.prefabs.values().map(|p| &p.root);
        let all = scene.entities.iter().chain(prefabs);
        all.for_each(|e| visit(e, f));
    }

    /// The platforms to look at `scene` on: the PC stands for all of them when
    /// nothing says that it is another thing on one.
    pub(crate) fn apart(&self, scene: &Scene) -> &'static [Target] {
        let mut apart = false;
        self.each_drawn(scene, &mut |e| apart |= !e.platforms.is_empty());
        if apart { &Target::EVERY } else { &[Target::Pc] }
    }

    /// Everything where it goes, with the portals called as `doors` says.
    fn put(
        &self,
        scene: &mut Scene,
        paths: &[Vec<usize>],
        names: &Names,
        logical: &str,
        keep: bool,
        doors: &Doors,
    ) -> Result<Vec<Replaced>, String> {
        let root = &self.prefabs[logical].root;
        let mut trees = Vec::new();
        for (name, moved) in &names.moved {
            for m in moved {
                trees.push((name, m, names.tree(name, m, doors)));
            }
        }
        let asked = paths.iter().enumerate().rev();
        let asked: HashMap<&[usize], usize> = asked.map(|(i, p)| (&p[..], i)).collect();
        trees.sort_by_key(|(_, m, _)| asked.get(&m.path[..]).copied());
        for e in &mut scene.entities {
            each_entity(e, &mut |e| rename(e, doors));
            each_ref(e, false, &mut |r, _| {
                if !is_relative(r) {
                    *r = names.follow(r);
                }
            });
        }
        let mut done = Vec::new();
        for (name, m, tree) in trees {
            let (overrides, lost) = differences(&tree, root, "");
            let mut instance = PrefabInstance {
                path: logical.to_string(),
                overrides,
            };
            let lost = m.lost.iter().chain(&lost);
            done.push(Replaced {
                entity: name.clone(),
                changes: instance.changes(),
                lost: lost.map(|l| format!("{name}: {l}")).collect(),
            });
            if !keep {
                instance.overrides.clear();
            }
            let entity = scene.get_mut(&m.path).ok_or("no entity at that path")?;
            if m.was.is_none() {
                let own = std::mem::take(&mut entity.children).into_iter();
                *entity = Entity {
                    transform: entity.transform,
                    visible: entity.visible,
                    platforms: entity.platforms.only_shown(),
                    part: entity.part,
                    children: own.filter(|c| m.stay.contains(&c.name)).collect(),
                    ..Entity::new(std::mem::take(&mut entity.name))
                };
            }
            entity.prefab = Some(instance);
        }
        Ok(done)
    }

    /// The entities at `paths` as what they are to be, and what else has a
    /// name in the scene.
    fn names<'a>(
        &'a self,
        scene: &Scene,
        paths: &[Vec<usize>],
        root: &'a Entity,
    ) -> Result<Names<'a>, String> {
        let all: BTreeSet<&[usize]> = paths.iter().map(Vec::as_slice).collect();
        let is_top = |p: &[usize]| !(1..p.len()).any(|n| all.contains(&p[..n]));
        let tops: BTreeSet<&[usize]> = all.iter().copied().filter(|p| is_top(p)).collect();
        let mut names = Names {
            root: &root.name,
            moved: BTreeMap::new(),
            others: HashMap::new(),
        };
        for path in &tops {
            let entity = scene.get(path).ok_or("no entity at that path")?;
            let name = scene.draw_name(path).ok_or("no entity at that path")?;
            let mut moved = Moved {
                path: path.to_vec(),
                was: None,
                tree: entity.clone(),
                lost: Vec::new(),
                stay: BTreeSet::new(),
            };
            match &entity.prefab {
                Some(i) => {
                    let (tree, _) = self.expand(i).map_err(|e| format!("{name}: {e}"))?;
                    moved.was = Some(tree.name.clone());
                    moved.tree = tree;
                    let old = &self.prefabs[&i.path].root;
                    let (_, stale, unfit) = fitting(i.overrides.clone(), old);
                    let said = |s| format!("what it changed in `{s}`, which `{}` has not", i.path);
                    moved.lost = stale.into_iter().map(said).chain(unfit).collect();
                }
                None => {
                    // Its place and whether it shows stay on the instance: the
                    // parts are where they were with a root that adds nothing.
                    moved.tree.transform = Transform::default();
                    moved.tree.visible = true;
                    if entity.platforms != root.platforms {
                        moved.tree.platforms = entity.platforms.but_shown();
                    }
                    // (An entity of the scene: easier to edit, and nothing
                    // that names it has to change.)
                    let ours = first_places(&root.children);
                    let all = entity.children.iter().map(|c| &c.name);
                    let stay = all.filter(|c| !ours.contains_key(c.as_str()));
                    moved.stay = stay.cloned().collect();
                }
            }
            names.moved.entry(name).or_default().push(moved);
        }
        let mut path = Vec::new();
        for (i, e) in scene.entities.iter().enumerate() {
            path.push(i);
            self.others(e, "", &mut path, &tops, &mut names.others);
            path.pop();
        }
        Ok(names)
    }

    fn others<'a>(
        &'a self,
        e: &Entity,
        parent: &str,
        path: &mut Vec<usize>,
        moved: &BTreeSet<&[usize]>,
        out: &mut HashMap<String, Vec<Option<&'a str>>>,
    ) {
        if moved.contains(&path[..]) {
            return;
        }
        let name = child_path(parent, &e.name);
        for (i, c) in e.children.iter().enumerate() {
            path.push(i);
            self.others(c, &name, path, moved, out);
            path.pop();
        }
        let prefab = e.prefab.as_ref().and_then(|i| self.prefabs.get(&i.path));
        let root = prefab.map(|p| p.root.name.as_str());
        out.entry(name).or_default().push(root);
    }
}

impl Names<'_> {
    /// Where the name path `r` of the scene leads after. One that leads
    /// nowhere, or to several entities, stays.
    fn follow(&self, r: &str) -> String {
        let mut to = self.leads(r);
        match (to.pop_first(), to.is_empty()) {
            (Some(one), true) => one,
            _ => r.to_string(),
        }
    }

    fn leads(&self, r: &str) -> BTreeSet<String> {
        let mut to = BTreeSet::new();
        let ends = r.match_indices('/').map(|(at, _)| at).chain([r.len()]);
        for at in ends {
            let (name, rest) = (&r[..at], r[at..].trim_start_matches('/'));
            for m in self.moved.get(name).into_iter().flatten() {
                to.extend(m.leads(name, rest, self.root));
            }
            let (first, _) = rest.split_once('/').unwrap_or((rest, ""));
            let others = self.others.get(name).into_iter().flatten();
            let mut others = others.filter(|root| rest.is_empty() || **root == Some(first));
            to.extend(others.next().map(|_| r.to_string()));
        }
        to
    }

    /// The tree of `m`, at `name`, with its names as they are after: its own
    /// from its root.
    fn tree(&self, name: &str, m: &Moved, doors: &Doors) -> Entity {
        let root = format!("{name}/{}", self.root);
        let mut tree = m.tree.clone();
        tree.children.retain(|c| !m.stay.contains(&c.name));
        each_entity(&mut tree, &mut |e| rename(e, doors));
        each_ref(&mut tree, false, &mut |r, nested| {
            if is_relative(r) {
                return; // (An instance's own, from its root as before.)
            }
            *r = self.follow(r);
            // (In an instance inside it, `./` is that one's root.)
            if !nested && let Some(short) = relative(r, &root) {
                *r = short;
            }
        });
        tree
    }

    /// Every name of a cell in a portal that can be written again: in the
    /// scene, and in what goes in an instance. (The others are in a prefab's
    /// file.)
    fn written(&self, scene: &Scene) -> BTreeSet<String> {
        let mut all = BTreeSet::new();
        let trees = self.moved.values().flatten().map(|m| &m.tree);
        for e in scene.entities.iter().chain(trees) {
            visit(e, &mut |e| {
                all.extend(cells_of(e).into_iter().flatten().cloned());
            });
        }
        all
    }

    /// Is the cell `now` of the scene after the cell `was` of the scene
    /// before? By its name; of several with that one, by its place too.
    fn is_cell(&self, before: &Rooms, was: usize, after: &Rooms, now: usize) -> bool {
        let ((was, place, size), (name, there, vis)) = (&before.cells[was], &after.cells[now]);
        let to = self.leads(was);
        let named = to.contains(name) || to.is_empty() && was == name;
        let mut called = after.cells.iter().filter(|(n, ..)| n == name);
        let alone = called.nth(1).is_none();
        named && (alone || size == vis && near(place, there))
    }

    /// The names in `written` that lead to another cell after on some platform,
    /// with the ones that lead to theirs on all of them, where there is one.
    /// Where there is none, one that leads to a cell, if they do not: another
    /// one is told, and none would stop the bake. One in `doors` already had
    /// its turn.
    fn astray(
        &self,
        written: &BTreeSet<String>,
        doors: &Doors,
        before: &[Rooms],
        after: &[Rooms],
    ) -> Doors {
        let mut more = Doors::new();
        for name in written.iter().filter(|n| !doors.contains_key(*n)) {
            // (Where no portal with it is drawn it may lead anywhere. One that
            // is drawn nowhere may be shown yet.)
            let hidden = !before.iter().any(|b| b.asked.contains(name));
            let both = before.iter().zip(after);
            let both = both.filter(|(b, _)| hidden || b.asked.contains(name));
            let was: Vec<_> = both
                .filter_map(|(b, a)| Some((b, b.cell(name)?, a)))
                .collect();
            let leads = |to: &str| {
                was.iter().all(|(before, was, after)| {
                    let now = after.cell(to);
                    now.is_some_and(|now| self.is_cell(before, *was, after, now))
                })
            };
            if !leads(name) {
                let to: BTreeSet<String> = was
                    .iter()
                    .flat_map(|(before, was, _)| {
                        let cell = &before.cells[*was].0;
                        let to = self.leads(cell);
                        // (One that did not move has the name it had.)
                        let stays = to.is_empty().then(|| cell.clone());
                        to.into_iter().chain(stays)
                    })
                    .collect();
                let found = |to: &str| was.iter().all(|(.., after)| after.cell(to).is_some());
                let to = match to.iter().find(|to| leads(to)) {
                    None if !found(name) => to.iter().find(|to| found(to)),
                    to => to,
                };
                more.extend(to.map(|to| (name.clone(), to.clone())));
            }
        }
        more
    }

    /// Tell of each portal that joins another cell after, and where.
    fn say(&self, before: &[Rooms], after: &[Rooms], done: &mut [Replaced]) {
        let all = before.iter().zip(after);
        let all = all.flat_map(|(before, after)| {
            let lost = self.lost(before, after, done).into_iter();
            lost.map(|l| (before.on, l))
        });
        let targets: Vec<Target> = before.iter().map(|b| b.on).collect();
        for ((at, said), these) in once(all.collect::<Vec<_>>()) {
            if let Some(d) = done.get_mut(at) {
                let on = on(&these, &targets);
                d.lost.push(format!("{}: {said}{on}", d.entity));
            }
        }
    }

    /// The portals that join another cell on one platform: in words, and which
    /// of `done` each is about.
    fn lost(&self, before: &Rooms, after: &Rooms, done: &[Replaced]) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        let mut portals: Vec<_> = before.portals.iter().collect();
        portals.sort_by_key(|(name, _)| *name);
        for (name, all) in portals {
            let to = self.follow(name);
            let joins = |was: usize, now: Option<usize>| {
                now.is_some_and(|now| self.is_cell(before, was, after, now))
            };
            // Of several with one name, which is which: the one in its place
            // that joins what it did, then the one in its place, then the next.
            let mut there = after.portals.get(&to).cloned().unwrap_or_default();
            there.sort_by_key(|(_, now)| now.is_none());
            let mut left: Vec<(Mat34, [usize; 2])> = Vec::new();
            for (place, was) in all.iter().filter_map(|(p, was)| Some((*p, (*was)?))) {
                let same = there.iter().position(|(p, now)| {
                    let both = (0..2).all(|side| joins(was[side], now.map(|now| now[side])));
                    near(&place, p) && both
                });
                match same {
                    Some(i) => drop(there.remove(i)),
                    None => left.push((place, was)),
                }
            }
            for (place, was) in left {
                if there.is_empty() {
                    break; // (It is not there: that is said of the part.)
                }
                let same = there.iter().position(|(p, _)| near(&place, p));
                let (_, now) = there.remove(same.unwrap_or(0));
                // (Told of the entity it is in, or one of its cells was. One that
                // joins none is so by the cell that moved.)
                let of = |n: &str| done.iter().position(|d| below(n, &d.entity).is_some());
                let moved = was.map(|was| of(&before.cells[was].0));
                let at = of(name).or(moved[0]).or(moved[1]).unwrap_or(0);
                for side in 0..2 {
                    let now = now.map(|now| now[side]);
                    let other = moved[side].is_none() && moved[1 - side].is_some();
                    if joins(was[side], now) || now.is_none() && other {
                        continue;
                    }
                    let cell = &before.cells[was[side]].0;
                    let now = match now {
                        Some(now) => format!("`{}`", after.cells[now].0),
                        None => "no cell".into(),
                    };
                    let said =
                        format!("the portal `{to}` joined the cell `{cell}`, and joins {now} now");
                    out.push((at, said));
                }
            }
        }
        out
    }
}

impl Rooms {
    /// What `scene` has on each of `targets`.
    fn of(scene: &Scene, lib: &Library, targets: &[Target]) -> Vec<Rooms> {
        let all = authored(scene, lib).entities;
        let on = |on: &Target| {
            let mut rooms = Rooms {
                on: *on,
                cells: Vec::new(),
                portals: HashMap::new(),
                asked: BTreeSet::new(),
            };
            let mut shown: Vec<bool> = Vec::new();
            for e in &all {
                let up = e.parent.is_none_or(|p| shown[p]);
                let own = e.entity.platforms.get(*on);
                shown.push(up && Variant::shows(own, e.entity.visible));
                if let (Some(true), Some(names)) = (shown.last(), cells_of(&e.entity)) {
                    rooms.asked.extend(names.map(String::clone));
                }
            }
            for i in resolve_for(scene, lib, 0.0, *on).items {
                // (One that found no cell is ignored: it is no portal there.)
                let joins = match i.vis {
                    Some(VisVolume::Portal { a, b, .. }) => Some([a, b].map(usize::from)),
                    Some(cell) => {
                        rooms.cells.push((i.name, i.matrix, cell));
                        continue;
                    }
                    None => None,
                };
                let all = rooms.portals.entry(i.name).or_default();
                all.push((i.matrix, joins));
            }
            rooms
        };
        targets.iter().map(on).collect()
    }

    /// The cell a portal finds by `name`.
    fn cell(&self, name: &str) -> Option<usize> {
        self.cells.iter().position(|(c, ..)| name_matches(c, name))
    }
}

impl Moved {
    /// Where `rest`, below the entity's name path `name`, is after, if there
    /// is such a thing in it.
    fn leads(&self, name: &str, rest: &str, root: &str) -> Option<String> {
        let (first, below) = rest.split_once('/').unwrap_or((rest, ""));
        let part = match &self.was {
            Some(_) if rest.is_empty() => return Some(name.to_string()),
            Some(was) if was == first => below,
            // (The instance's own children are the scene's others: they stay.)
            Some(_) => return None,
            None if self.stay.contains(first) => {
                return is_there(&self.tree, rest).then(|| child_path(name, rest));
            }
            None => rest,
        };
        let to = || format!("{name}/{root}");
        is_there(&self.tree, part).then(|| match part {
            "" => to(),
            _ => child_path(&to(), part),
        })
    }
}

/// Is there something at `path` in `e`? (In an instance inside it there is.)
fn is_there(e: &Entity, path: &str) -> bool {
    let mut e = e;
    for name in path.split('/').filter(|n| !n.is_empty()) {
        match e.children.iter().find(|c| c.name == name) {
            Some(c) => e = c,
            None => return e.prefab.is_some(),
        }
    }
    true
}

/// The names of the two cells a portal joins.
fn cells_of(e: &Entity) -> Option<[&String; 2]> {
    match &e.vis {
        Some(VisComponent::Portal { a, b, .. }) => Some([a, b]),
        _ => None,
    }
}

/// Have a portal call its cells as `doors` says.
fn rename(e: &mut Entity, doors: &Doors) {
    if let Some(VisComponent::Portal { a, b, .. }) = &mut e.vis {
        for name in [a, b] {
            if let Some(to) = doors.get(name) {
                name.clone_from(to);
            }
        }
    }
}

/// Is it the same place, but for what a sum of floats may lose?
fn near(a: &Mat34, b: &Mat34) -> bool {
    let mut both = a.m.iter().flatten().zip(b.m.iter().flatten());
    both.all(|(a, b)| (a - b).abs() <= 1e-4 * a.abs().max(1.0))
}

/// [`each_entity`], to look only.
fn visit(e: &Entity, f: &mut dyn FnMut(&Entity)) {
    f(e);
    let overrides = e.prefab.iter().flat_map(|i| &i.overrides);
    let added = overrides.flat_map(|o| &o.added);
    for c in added.chain(&e.children) {
        visit(c, f);
    }
}

/// `e`, what is under it, and what the instances in it add.
fn each_entity(e: &mut Entity, f: &mut dyn FnMut(&mut Entity)) {
    f(e);
    let overrides = e.prefab.iter_mut().flat_map(|i| &mut i.overrides);
    let added = overrides.flat_map(|o| &mut o.added);
    for c in added.chain(&mut e.children) {
        each_entity(c, f);
    }
}

/// What an instance changes in the part `theirs` (at `target` in its prefab)
/// to have `mine` there, and what no override says.
fn differences(mine: &Entity, theirs: &Entity, target: &str) -> (Vec<Override>, Vec<String>) {
    let (mut o, mut lost) = own_differences(mine, theirs, target);
    let mut out = Vec::new();
    let pairs = pairs(&theirs.children, &mine.children);
    let firsts = first_places(&theirs.children);
    let mut left: Vec<Option<&Entity>> = mine.children.iter().map(Some).collect();
    for (i, (c, at)) in theirs.children.iter().zip(pairs).enumerate() {
        let part = at.and_then(|at| left[at].take());
        let their = child_path(target, &c.name);
        let part = part.map(|e| (e, differences(e, c, &their)));
        match part {
            Some((_, (diff, gone))) if diff.is_empty() && gone.is_empty() => {}
            _ if !nameable(&theirs.children, &firsts, i) => {
                lost.push(format!("`{}`, which no override can name", c.name));
            }
            Some((_, (diff, gone))) if gone.is_empty() => out.extend(diff),
            // Not there, or there and not to be said: whole.
            other => {
                out.push(Override {
                    target: their,
                    removed: true,
                    ..Override::default()
                });
                o.added.extend(other.map(|(mine, _)| mine.clone()));
            }
        }
    }
    o.added.extend(left.into_iter().flatten().cloned());
    if !o.is_empty() {
        out.insert(0, o);
    }
    (out, lost)
}
