//! An instance edited as the entities it shows (issue #334, ADR 0103 §3):
//! [opened](Library::open_instance) in its scene, worked on like anything
//! else, and closed, which writes what is different as overrides.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

use crate::changes::{
    Changed, NO_NAME, absolute, child_path, each_ref, first_kind, first_places, instance_at, like,
    nameable, own_differences, pairs, relative, same, same_but_name, swap, target_path,
};
use crate::prefab::{Override, PrefabInstance, Swap, find_by_name_path_ref};
use crate::{Entity, Library, ModelComponent, Scene};

/// What an edit of an instance did ([`Library::edit_instance`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edited {
    /// The instance says something else now.
    pub changed: bool,
    /// What the edit cost that nobody asked for, in words: a part that was
    /// moved or renamed, with more, stopped following the prefab.
    pub notes: Vec<String>,
}

/// An instance [opened](Library::open_instance) in its scene.
#[derive(Clone, Debug)]
#[must_use = "the scene has the instance unpacked until it is closed"]
pub struct Opened {
    /// The instance's entity, and which of its children the parts are. Who
    /// moves the entity while it is open says so here.
    pub path: Vec<usize>,
    pub at: usize,
    /// The entity as it was, and its name path.
    closed: Entity,
    name: String,
    /// The parts as they were opened, and with their names as the files write
    /// them.
    tree: Entity,
    was: Entity,
    /// The prefab's own then: what the edit is an edit of, whatever becomes of
    /// the prefab in the meantime.
    prefab: Entity,
}

impl Library {
    /// Give `inst` the tree `edited`: the one it [expands](Self::expand) to
    /// after somebody worked on it, its references from its root (`./x`). Only
    /// what differs is written; what `inst` says already stays, a stale
    /// change too, and a value put back to the prefab's follows it again.
    ///
    /// What an instance can not have of its own is an error, and `inst` stays
    /// as it was. (The name of the root and the order of the parts are not
    /// looked at.)
    pub fn edit_instance(
        &self,
        inst: &mut PrefabInstance,
        edited: &Entity,
    ) -> Result<Edited, String> {
        let (was, _) = self.expand(inst)?;
        edit(inst, &self.prefabs[&inst.path].root, &was, edited)
    }

    /// What `inst` says that the prefab it is of now has nothing for, `was`
    /// having said some of it already.
    fn amiss(&self, inst: &PrefabInstance, was: &[Override]) -> Vec<String> {
        let Some(prefab) = self.prefabs.get(&inst.path) else {
            return vec![format!("`{}` is not a prefab here", inst.path)];
        };
        if let Some(why) = self.broken(&inst.path) {
            return vec![format!("prefab `{}`: {why}", inst.path)];
        }
        let of = |o: &Override| match find_by_name_path_ref(&prefab.root, &o.target) {
            None => vec![format!("`{}` is not in `{}`", o.target, inst.path)],
            Some(_) => o.problems(&prefab.root),
        };
        let before: Vec<String> = was.iter().flat_map(of).collect();
        let now = inst.overrides.iter().flat_map(of);
        now.filter(|a| !before.contains(a)).collect()
    }

    /// Open the instance at `path` in its scene: its parts are entities like
    /// any other, under it and after its own children, until
    /// [`close_instance`](Self::close_instance). What draws, saves or keeps a
    /// scene has to see it closed.
    pub fn open_instance(&self, scene: &mut Scene, path: &[usize]) -> Result<Opened, String> {
        let name = scene.draw_name(path).ok_or("no entity at that path")?;
        let instance = instance_at(scene, path)?;
        let (was, _) = self.expand(instance)?;
        let prefab = self.prefabs[&instance.path].root.clone();
        let mut tree = was.clone();
        let root = format!("{name}/{}", tree.name);
        each_ref(&mut tree, false, &mut |r, nested| {
            if !nested {
                *r = absolute(r, &root);
            }
        });
        let entity = scene.get_mut(path).ok_or("no entity at that path")?;
        let closed = entity.clone();
        entity.prefab = None;
        entity.children.push(tree.clone());
        Ok(Opened {
            path: path.to_vec(),
            at: closed.children.len(),
            closed,
            name,
            tree,
            was,
            prefab,
        })
    }

    /// Close an instance [opened](Self::open_instance) in the scene: what was
    /// changed in its parts is what it changes in its prefab
    /// ([`edit_instance`](Self::edit_instance)).
    ///
    /// - What an instance can not have of its own is an error, and the entity
    ///   is what it was when it was opened, its own children too: **everything
    ///   done while it was open is gone**. A tool keeps a copy of the entity
    ///   before it closes, to give the person their work back beside the reason.
    /// - A prefab that changed in the library in the meantime changes nothing of
    ///   the edit: what is said is what somebody changed in the parts as they
    ///   were opened, and the rest follows the new one. A change that the new
    ///   one has no place for is in [`Edited::notes`].
    /// - An entity at [`Opened::path`] that is not the opened one (something
    ///   before it came or went, it is closed already) is an error, and
    ///   nothing in the scene is touched: with the right path it can be closed
    ///   still.
    /// - The parts have the order the prefab gives them, and what the instance
    ///   adds comes after them: parts put in another order alone are no
    ///   change, and go back to it.
    pub fn close_instance(&self, scene: &mut Scene, opened: &Opened) -> Result<Edited, String> {
        let name = opened.name_now(scene)?;
        let entity = scene.get_mut(&opened.path);
        let entity = entity.ok_or("no entity at that path")?;
        let edited = self.closed(entity, opened, &name);
        if edited.is_err() {
            *entity = opened.closed.clone();
        }
        edited
    }

    fn closed(&self, entity: &mut Entity, opened: &Opened, name: &str) -> Result<Edited, String> {
        let Opened { tree, closed, .. } = opened;
        let mut instance = closed.prefab.clone().ok_or("not an instance")?;
        let at = opened.parts_in(entity).ok_or_else(|| {
            format!(
                "`{}` is the root of `{}`: it can not be removed or renamed in an instance",
                tree.name, instance.path
            )
        })?;
        let mut parts = entity.children.remove(at);
        let mut edited = Edited::default();
        if parts != *tree {
            // (The entity may have another name by now.)
            let roots = [name, &opened.name].map(|n| format!("{n}/{}", tree.name));
            let from_root = |parts: &mut Entity| {
                each_ref(parts, false, &mut |r, nested| {
                    let short = roots.iter().find_map(|root| relative(r, root));
                    if !nested && let Some(short) = short {
                        *r = short;
                    }
                });
            };
            from_root(&mut parts);
            let mut was = opened.was.clone();
            if *name == opened.name {
                // (Written from the scene's root by hand: it still leads there.)
                from_root(&mut was);
            }
            let before = instance.overrides.clone();
            edited = edit(&mut instance, &opened.prefab, &was, &parts)?;
            let now = self.prefabs.get(&instance.path);
            if now.is_none_or(|now| now.root != opened.prefab) {
                let amiss = self.amiss(&instance, &before).into_iter();
                let of_new = |a| format!("the prefab changed while it was open: {a}");
                edited.notes.extend(amiss.map(of_new));
            }
        }
        entity.prefab = Some(instance);
        Ok(edited)
    }
}

/// Give `inst`, which had the parts `was`, the parts `edited`. `root` is its
/// prefab's tree.
fn edit(
    inst: &mut PrefabInstance,
    root: &Entity,
    was: &Entity,
    edited: &Entity,
) -> Result<Edited, String> {
    let mut edit = Edit::new(root, &inst.overrides);
    edit.part(edited, was, root, "")?;
    let (overrides, notes) = edit.done();
    let mut both = overrides.iter().zip(&inst.overrides);
    let changed = overrides.len() != inst.overrides.len() || !both.all(|(now, was)| same(now, was));
    inst.overrides = overrides;
    Ok(Edited { changed, notes })
}

impl Opened {
    /// The name path of the opened entity, if it is where it was.
    fn name_now(&self, scene: &Scene) -> Result<String, String> {
        let gone = || {
            format!(
                "`{}` is not at the path it was opened at, or can not be told from another: it \
                 was closed, something before it came or went, or it has another name now and \
                 there is still an entity with the old one beside it",
                self.name
            )
        };
        let entity = scene.get(&self.path).ok_or_else(gone)?;
        let name = scene.draw_name(&self.path).ok_or_else(gone)?;
        let parent = &self.path[..self.path.len() - 1];
        let siblings = match scene.get(parent) {
            Some(parent) => &parent.children,
            None => &scene.entities,
        };
        // (An instance beside it is not the open one, whatever its name.)
        let called = |e: &&Entity| e.name == self.closed.name && e.prefab.is_none();
        let called = siblings.iter().filter(called);
        let is_open = entity.prefab.is_none();
        let has_parts = entity.children.iter().any(|c| c.name == self.tree.name);
        let is_it = match (entity.name == self.closed.name, has_parts) {
            (true, true) => true,
            // Called something else since.
            (false, true) => called.count() == 0,
            // The parts' root is gone, if it is no other entity of that name.
            (true, false) => called.count() == 1 && name == self.name,
            (false, false) => false,
        };
        if is_open && is_it {
            Ok(name)
        } else {
            Err(gone())
        }
    }

    /// Which child of `entity` the parts are: the instance's own children may
    /// have come and gone, one with the name of the parts' root too.
    fn parts_in(&self, entity: &Entity) -> Option<usize> {
        let tree = &self.tree;
        let own = |e: &Entity| self.closed.children.contains(e);
        let has_a_part = |e: &Entity| {
            let part = |c: &Entity| tree.children.iter().any(|t| t.name == c.name);
            e.children.iter().any(part)
        };
        let named = entity.children.iter().enumerate();
        let named: Vec<_> = named.filter(|(_, e)| e.name == tree.name).collect();
        if let [(at, e)] = named[..] {
            return (e == tree || !own(e)).then_some(at);
        }
        let mine = named.into_iter().filter(|(_, e)| *e == tree || !own(e));
        let best =
            mine.max_by_key(|(i, e)| (*e == tree, has_a_part(e), *i == self.at, Reverse(*i)));
        best.map(|(at, _)| at)
    }
}

/// The overrides of an instance while an edit goes through its parts.
struct Edit<'a> {
    root: &'a Entity,
    overrides: Vec<Override>,
    /// Name path of a part -> which of them are of it.
    of: HashMap<String, Vec<usize>>,
    /// The ones that changed: empty, they go.
    touched: HashSet<usize>,
    /// Parts of the prefab that were taken out, that were put back, and what
    /// was put in that is the instance's own.
    out: Vec<String>,
    back: Vec<String>,
    own: Vec<String>,
}

impl<'a> Edit<'a> {
    fn new(root: &'a Entity, overrides: &[Override]) -> Edit<'a> {
        let mut of: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, o) in overrides.iter().enumerate() {
            of.entry(target_path(&o.target)).or_default().push(i);
        }
        Edit {
            root,
            overrides: overrides.to_vec(),
            of,
            touched: HashSet::new(),
            out: Vec::new(),
            back: Vec::new(),
            own: Vec::new(),
        }
    }

    /// What is said of the part `target`, in one override to change.
    fn one(&mut self, target: &str, theirs: &Entity) -> &mut Override {
        let all = self.of.entry(target.to_string()).or_default();
        let at = match all.pop() {
            Some(last) => {
                let mut older = all.drain(..);
                if let Some(first) = older.next() {
                    let kind = first_kind(theirs);
                    let mut joined = std::mem::take(&mut self.overrides[first]);
                    self.touched.insert(first);
                    for i in older.chain([last]) {
                        let next = std::mem::take(&mut self.overrides[i]);
                        joined.merge(next, kind);
                        self.touched.insert(i);
                    }
                    self.overrides[last] = joined;
                }
                last
            }
            None => {
                self.overrides.push(Override {
                    target: target.to_string(),
                    ..Override::default()
                });
                self.overrides.len() - 1
            }
        };
        self.of.insert(target.to_string(), vec![at]);
        self.touched.insert(at);
        &mut self.overrides[at]
    }

    /// `mine` is the part `target` now and `was` as the instance had it;
    /// `theirs` is the prefab's.
    fn part(
        &mut self,
        mine: &Entity,
        was: &Entity,
        theirs: &Entity,
        target: &str,
    ) -> Result<(), String> {
        self.fields(mine, was, theirs, target)?;
        self.children(mine, was, theirs, target)
    }

    fn fields(
        &mut self,
        mine: &Entity,
        was: &Entity,
        theirs: &Entity,
        target: &str,
    ) -> Result<(), String> {
        let (now, mut lost) = own_differences(mine, was, target);
        // (Taking away the shadow the instance gave says nothing new.)
        let bare = mine.shadow.is_none() && theirs.shadow.is_none() && was.shadow.is_some();
        if bare {
            lost.retain(|l| l != "shadow");
        }
        if !lost.is_empty() {
            let part = if target.is_empty() {
                &self.root.name
            } else {
                target
            };
            return Err(format!(
                "`{part}` can not have its own {} in an instance: change the prefab, or unpack",
                lost.join(", ")
            ));
        }
        let mut changes = now.changes();
        if changes.is_empty() && !bare {
            return Ok(());
        }
        let first = first_kind(theirs);
        let (mut want, _) = own_differences(mine, theirs, target);
        let o = self.one(target, theirs);
        if bare {
            o.shadow = None;
        }
        let of_model =
            |c: &Changed| matches!(c, Changed::Model | Changed::Material | Changed::Tint);
        if changes.extract_if(.., |c| of_model(c)).count() > 0 {
            say_model(o, &mine.model, &was.model, &theirs.model);
        }
        for what in changes {
            // The prefab's own value is said by saying nothing.
            let new = want.take_either(&what, first);
            if new.is_empty() {
                o.take_either(&what, first);
            } else {
                o.merge(new, first);
            }
        }
        Ok(())
    }

    fn children(
        &mut self,
        mine: &Entity,
        was: &Entity,
        theirs: &Entity,
        target: &str,
    ) -> Result<(), String> {
        if mine.children.is_empty() && was.children.is_empty() {
            return Ok(());
        }
        // What the instance has there: the prefab's that it did not take out,
        // then what it adds, in the order of its overrides.
        let firsts = first_places(&theirs.children);
        let can_name = |i: usize| nameable(&theirs.children, &firsts, i);
        let is_out = |i: &usize| {
            let of = self.of.get(&child_path(target, &theirs.children[*i].name));
            let mut of = of.into_iter().flatten();
            can_name(*i) && of.any(|o| self.overrides[*o].removed)
        };
        let (gone, there): (Vec<usize>, Vec<usize>) = (0..theirs.children.len()).partition(is_out);
        let mut gone: HashSet<usize> = gone.into_iter().collect();
        let pairs = pairs(&was.children, &mine.children);
        let taken: HashSet<usize> = pairs.iter().flatten().copied().collect();
        let new = mine.children.iter().enumerate();
        let mut new: Vec<&Entity> = new
            .filter(|(i, _)| !taken.contains(i))
            .map(|(_, e)| e)
            .collect();
        let mut own = Vec::new();
        for (k, (c, now)) in was.children.iter().zip(pairs).enumerate() {
            let mut now = now.map(|i| &mine.children[i]);
            let renamed = |new: &[&Entity]| new.iter().position(|e| same_but_name(e, c));
            let Some(&i) = there.get(k) else {
                // (Its own: it is renamed where it is.)
                if now.is_none() {
                    now = renamed(&new).map(|at| new.remove(at));
                }
                if !now.is_some_and(|now| same(now, c)) {
                    own.push((k - there.len(), now));
                }
                continue;
            };
            let part = child_path(target, &c.name);
            match now {
                Some(now) if can_name(i) => self.part(now, c, &theirs.children[i], &part)?,
                Some(now) if same(now, c) => {}
                None if can_name(i) => {
                    // (With nothing in it there is no telling: one out, one in.)
                    let empty = *c == Entity::new(&*c.name);
                    if let Some(to) = renamed(&new).filter(|_| !empty).map(|at| new[at]) {
                        return Err(format!(
                            "`{part}` can not be called `{}` in one instance: rename it in the \
                             prefab",
                            to.name
                        ));
                    }
                    self.out.push(part);
                }
                _ => {
                    return Err(format!(
                        "`{part}` can not be changed in one instance, {NO_NAME}: rename it in \
                         the prefab"
                    ));
                }
            }
        }
        let mut more = Vec::new();
        for e in new {
            // (A part taken out before and put back as the prefab has it.)
            let of_theirs = firsts.get(e.name.as_str());
            let back = of_theirs.filter(|i| gone.contains(i) && same(&theirs.children[**i], e));
            let path = child_path(target, &e.name);
            match back {
                Some(i) => {
                    gone.remove(i);
                    self.back.push(path);
                }
                None => {
                    self.own.push(path);
                    more.push(e.clone());
                }
            }
        }
        if !own.is_empty() || !more.is_empty() {
            let o = self.one(target, theirs);
            for (nth, now) in own.into_iter().rev() {
                match now {
                    Some(e) => o.added[nth] = e.clone(),
                    None => drop(o.added.remove(nth)),
                }
            }
            o.added.extend(more);
        }
        Ok(())
    }

    /// The overrides after it, and what there is to tell.
    fn done(self) -> (Vec<Override>, Vec<String>) {
        let moot: BTreeSet<&str> = self.out.iter().chain(&self.back).map(|s| &**s).collect();
        // (What was said of a part that is gone, and of what was under it.)
        let is_moot = |target: &str| {
            let path = target_path(target);
            let ends = path.match_indices('/').map(|(at, _)| at);
            let mut ups = ends.chain([path.len()]).map(|at| &path[..at]);
            !moot.is_empty() && ups.any(|up| moot.contains(up))
        };
        let touched = |i: &usize| self.touched.contains(i);
        let left = self.overrides.into_iter().enumerate();
        let left = left.filter(|(i, o)| !(touched(i) && o.is_empty() || is_moot(&o.target)));
        let mut overrides: Vec<Override> = left.map(|(_, o)| o).collect();
        overrides.extend(self.out.iter().map(|part| Override {
            target: part.clone(),
            removed: true,
            ..Override::default()
        }));
        let mut notes = Vec::new();
        if !self.out.is_empty() && !self.own.is_empty() {
            let list = |all: &[String]| {
                let some: Vec<_> = all.iter().take(3).map(|n| format!("`{n}`")).collect();
                let more = if all.len() > 3 { ", …" } else { "" };
                format!("{}{more}", some.join(", "))
            };
            notes.push(format!(
                "{} not in this instance any more, and {} its own: a part that was moved, or \
                 renamed and changed, stops following the prefab",
                match &self.out[..] {
                    [one] => format!("`{one}` is"),
                    all => format!("{} are", list(all)),
                },
                match &self.own[..] {
                    [one] => format!("`{one}` is"),
                    all => format!("{} are", list(all)),
                },
            ));
        }
        (overrides, notes)
    }
}

/// Have `o`, an override of a part whose model in the prefab is `theirs`, give
/// it `mine` instead of `was`: with the material and the tint alone where that
/// is all there is.
fn say_model(
    o: &mut Override,
    mine: &Option<ModelComponent>,
    was: &Option<ModelComponent>,
    theirs: &Option<ModelComponent>,
) {
    if mine == theirs {
        return (o.model, o.material, o.tint) = (None, None, None);
    }
    let own = match &o.model {
        Some(Swap::Replace(model)) => Some(model.clone()),
        _ => None,
    };
    let said = o.model.is_some();
    match (mine, &own, theirs) {
        // As the prefab's again, after the instance had another.
        (Some(m), _, Some(under)) if said && like(m, under) => {
            o.model = None;
            o.material = m.material.clone().filter(|_| m.material != under.material);
            o.tint = m.tint.filter(|_| m.tint != under.tint);
        }
        (Some(m), Some(under), _) | (Some(m), None, Some(under)) if like(m, under) => {
            let was = was.as_ref();
            if was.is_none_or(|w| w.material != m.material) {
                o.material = m.material.clone().filter(|_| m.material != under.material);
            }
            if was.is_none_or(|w| w.tint != m.tint) {
                o.tint = m.tint.filter(|_| m.tint != under.tint);
            }
        }
        _ => (o.model, o.material, o.tint) = (Some(swap(mine)), None, None),
    }
}
