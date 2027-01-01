//! An instance edited as the entities it shows (issue #334, ADR 0103 §3):
//! [opened](Library::open_instance) in its scene, worked on like anything
//! else, and closed, which writes what is different as overrides.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

use crate::changes::{
    Changed, NO_NAME, absolute, child_path, each_ref, first_kind, first_places, instance_at, like,
    nameable, own_differences, pairs, relative, same, same_but_name, swap, target_path,
};
use crate::prefab::{BlockOverride, Override, PrefabInstance, Swap, find_by_name_path_ref};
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
    /// The entities beside it then, to tell it from them.
    beside: Vec<Beside>,
}

/// An entity beside an instance when it was opened.
#[derive(Clone, Debug)]
struct Beside {
    name: String,
    /// It has a part with the name of the parts' root, or would, unpacked:
    /// it might be taken for the open one.
    alike: bool,
    /// It, when it is one that has.
    plain: Option<Entity>,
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

    /// `inst`, after an edit of it as an instance of `opened`, as one of the
    /// prefab there is now. `was` is what it said before the edit: that is not
    /// touched, nor told of. The answer is what of the edit has no place in the
    /// new prefab.
    fn follow(&self, inst: &mut PrefabInstance, was: &[Override], opened: &Entity) -> Vec<String> {
        let Some(prefab) = self.prefabs.get(&inst.path) else {
            return vec![format!("`{}` is not a prefab here", inst.path)];
        };
        if let Some(why) = self.broken(&inst.path) {
            return vec![format!("prefab `{}`: {why}", inst.path)];
        }
        let mut before: HashMap<String, Vec<&Override>> = HashMap::new();
        for o in was {
            before.entry(target_path(&o.target)).or_default().push(o);
        }
        let mut notes = Vec::new();
        inst.overrides.retain_mut(|o| {
            let target = target_path(&o.target);
            let new = new_in(o, before.get(&target).into_iter().flatten().copied());
            if new.is_empty() {
                return true;
            }
            let Some(part) = find_by_name_path_ref(&prefab.root, &target) else {
                // (Taken out here and there: there is nothing left to say.)
                o.removed &= !new.removed;
                if !o.is_empty() {
                    notes.push(format!("`{target}` is not in `{}`", inst.path));
                }
                return !o.is_empty();
            };
            // A value of the first block is of the one that was the first.
            let first = find_by_name_path_ref(opened, &target).and_then(first_kind);
            let mut new = new;
            if let Some(kind) = first.filter(|_| first != first_kind(part)) {
                for what in new.changes() {
                    if !matches!(what, Changed::Prop(_)) {
                        continue;
                    }
                    let as_block = |o: &mut Override| {
                        let fields = o.take(&what).props;
                        let block = BlockOverride {
                            kind: kind.to_string(),
                            fields,
                            ..BlockOverride::default()
                        };
                        let one = Override {
                            blocks: vec![block],
                            ..Override::default()
                        };
                        o.merge(one, None);
                    };
                    as_block(o);
                    as_block(&mut new);
                }
            }
            let was = find_by_name_path_ref(opened, &target);
            let differs = was.is_some_and(|was| was != part);
            if differs && called(&prefab.root, &target) != called(opened, &target) {
                notes.push(format!(
                    "there are not as many parts called `{target}` in `{}` as there were, and the \
                     change is of the first",
                    inst.path
                ));
            }
            if was.is_some_and(|was| blocks_like(was, &new) != blocks_like(part, &new)) {
                notes.push(format!(
                    "`{target}` has not as many blocks of a kind in `{}` as it had, and the \
                     change is of the one in that place",
                    inst.path
                ));
            }
            notes.extend(new.problems(&prefab.root));
            true
        });
        notes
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
        let entity = scene.get(path).ok_or("no entity at that path")?;
        let others = beside(scene, path).filter(|e| !std::ptr::eq(*e, entity));
        let others = others.map(|e| {
            let has = has_part(e, &tree.name);
            let prefab = e.prefab.as_ref().and_then(|i| self.prefabs.get(&i.path));
            Beside {
                name: e.name.clone(),
                alike: has || prefab.is_some_and(|p| p.root.name == tree.name),
                plain: has.then(|| e.clone()),
            }
        });
        let beside = others.collect();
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
            beside,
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
    ///   (Where it may be another one of its name, it is left as it is.)
    /// - A prefab that changed in the library in the meantime changes nothing of
    ///   the edit: what is said is what somebody changed in the parts as they
    ///   were opened, and the rest follows the new one. A change that the new
    ///   one has no place for is in [`Edited::notes`].
    /// - An entity at [`Opened::path`] that is not the opened one (something
    ///   before it came or went, it is gone, it is closed already), or that may
    ///   be another one, is an error, and nothing in the scene is touched: with
    ///   the right path, or its old name, it can be closed still. It is told
    ///   from the others by the names: its own, and those that were beside it.
    /// - The parts have the order the prefab gives them, and what the instance
    ///   adds comes after them: parts put in another order alone are no
    ///   change, and go back to it.
    pub fn close_instance(&self, scene: &mut Scene, opened: &Opened) -> Result<Edited, String> {
        let (name, sure) = opened.name_now(scene)?;
        let entity = scene.get_mut(&opened.path);
        let entity = entity.ok_or("no entity at that path")?;
        let mut now = entity.clone();
        let edited = self.closed(&mut now, opened, &name);
        if edited.is_ok() {
            *entity = now;
        } else if sure {
            // (Which file it is in is where it is, not what was edited.)
            let part = entity.part;
            *entity = opened.closed.clone();
            entity.part = part;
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
                let amiss = self.follow(&mut instance, &before, &opened.prefab);
                let of_new = |a| format!("the prefab changed while it was open: {a}");
                edited.notes.extend(amiss.into_iter().map(of_new));
                edited.changed = differs(&instance.overrides, &before);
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
    let changed = differs(&overrides, &inst.overrides);
    inst.overrides = overrides;
    Ok(Edited { changed, notes })
}

fn differs(now: &[Override], was: &[Override]) -> bool {
    now.len() != was.len() || !now.iter().zip(was).all(|(now, was)| same(now, was))
}

/// What `o` says of its part that none of `was`, of the same one, did.
fn new_in<'a>(o: &Override, was: impl Iterator<Item = &'a Override>) -> Override {
    let mut new = o.clone();
    let mut added = std::mem::take(&mut new.added);
    for old in was {
        added.retain(|e| !old.added.iter().any(|a| same(a, e)));
        let mut old = Override {
            target: o.target.clone(),
            added: Vec::new(),
            ..old.clone()
        };
        for what in old.changes() {
            let said = old.take(&what);
            let mut left = new.clone();
            if same(&left.take(&what), &said) {
                new = left;
            }
        }
    }
    new.added = added;
    new
}

/// How many parts have the name, at each step of the way to `target`.
fn called(root: &Entity, target: &str) -> Vec<usize> {
    let mut part = Some(root);
    let names = target.split('/').filter(|n| !n.is_empty());
    let steps = names.map_while(|name| {
        let all = &part?.children;
        part = all.iter().find(|c| c.name == name);
        Some(all.iter().filter(|c| c.name == name).count())
    });
    steps.collect()
}

/// How many blocks of its kind a change of `part` in `new` is one of.
fn blocks_like(part: &Entity, new: &Override) -> Vec<usize> {
    let kinds = new.blocks.iter().map(|b| b.kind.as_str());
    let kinds = kinds.chain(first_kind(part).filter(|_| !new.props.is_empty()));
    let count = |kind: &str| part.blocks().filter(|b| b.kind == kind).count();
    kinds.map(count).collect()
}

/// The entity at `path` and its brothers.
fn beside<'a>(scene: &'a Scene, path: &[usize]) -> impl Iterator<Item = &'a Entity> {
    let parent = path.split_last().and_then(|(_, up)| scene.get(up));
    let all = parent.map_or(&scene.entities, |p| &p.children);
    all.iter()
}

/// `e` alone: without its name, its prefab, what is under it and the file of
/// the level it is in.
fn bare(e: &Entity) -> Entity {
    Entity {
        name: String::new(),
        prefab: None,
        children: Vec::new(),
        part: 0,
        ..e.clone()
    }
}

/// Is `e` no instance, with a child of that name?
fn has_part(e: &Entity, name: &str) -> bool {
    e.prefab.is_none() && e.children.iter().any(|c| c.name == name)
}

impl Opened {
    /// The name path of the opened entity, if it is where it was, and whether
    /// it can be no other: one with its name that was beside it, and had parts
    /// like it, may have gone, or be this one.
    fn name_now(&self, scene: &Scene) -> Result<(String, bool), String> {
        let gone = || {
            format!(
                "`{}` is not at the path it was opened at, or can not be told from another: it \
                 was closed or taken out, something before it came or went, or it has another name \
                 now, and there is one more with the old one beside it, or one like it more or less",
                self.name
            )
        };
        let entity = scene.get(&self.path).ok_or_else(gone)?;
        let name = scene.draw_name(&self.path).ok_or_else(gone)?;
        let root = &self.tree.name;
        let others = beside(scene, &self.path).filter(|e| !std::ptr::eq(*e, entity));
        let mut others: Vec<&Entity> = others.collect();
        // How many of a name there are beside it, and were.
        let mut now: HashMap<&str, usize> = HashMap::new();
        for e in &others {
            *now.entry(&e.name).or_default() += 1;
        }
        let now = |name: &str| now.get(name).copied().unwrap_or(0);
        let mut was: HashMap<&str, usize> = HashMap::new();
        for e in &self.beside {
            *was.entry(&e.name).or_default() += 1;
        }
        let was = |name: &str| was.get(name).copied().unwrap_or(0);
        let plain = || self.beside.iter().filter_map(|b| b.plain.as_ref());
        // Is one beside it, whatever its name, more like the open one than it?
        let rival = |e: &Entity| {
            let known = || plain().any(|p| p == e);
            self.has_the_parts(e) && self.has_its_own(e) && !known()
        };
        let mut sure = true;
        let is_it = match (entity.name == self.closed.name, has_part(entity, root)) {
            (true, true) => {
                // The ones like it that are not there, or not as they were.
                let gone: Vec<_> = plain()
                    .filter(|twin| twin.name == entity.name)
                    .filter(|twin| {
                        let at = others.iter().position(|e| e == twin);
                        at.map(|at| others.swap_remove(at)).is_none()
                    })
                    .collect();
                sure = gone.is_empty();
                (!gone.contains(&entity) || self.unpacked() == *entity)
                    && (self.has_its_own(entity) || !others.iter().any(|e| rival(e)))
                    // (Of one that went elsewhere with its parent, that is another's.)
                    && (name == self.name || !self.is_at_home(scene))
            }
            // Called something else since: a name nobody had, with the parts, and
            // all who might be taken for it are there still.
            (false, true) => {
                let mut like = self.beside.iter().filter(|b| b.alike);
                // (With something else of its own, it may be one made since.)
                sure = self.has_its_own(entity);
                let new = |e: &Entity| now(&e.name) > was(&e.name) && self.has_the_parts(e);
                // One that was beside it, called something else.
                let other = |e: &Entity| same_but_name(e, entity) && !others.contains(&e);
                let is_other = plain().any(other) && !same_but_name(&self.unpacked(), entity);
                !is_other
                    && self.has_the_parts(entity)
                    && (sure || !others.iter().any(|e| new(e) || rival(e)))
                    && now(&self.closed.name) <= was(&self.closed.name)
                    && now(&entity.name) >= was(&entity.name)
                    && like.all(|b| now(&b.name) >= was(&b.name))
            }
            // The parts' root is gone, if it is no other entity of that name.
            (true, false) => {
                let mut called = others.iter().filter(|e| e.name == entity.name);
                // (With something else under it, it may be one made since.)
                let own = &self.closed.children;
                let known = |c: &Entity| own.contains(c) || self.has_a_part(c);
                sure = entity.children.iter().all(known);
                name == self.name
                    && now(&entity.name) >= was(&entity.name)
                    && !called.any(|e| has_part(e, root))
            }
            (false, false) => false,
        };
        if entity.prefab.is_none() && is_it {
            Ok((name, sure))
        } else {
            Err(gone())
        }
    }

    /// The entity as it was once opened.
    fn unpacked(&self) -> Entity {
        let mut opened = self.closed.clone();
        opened.prefab = None;
        opened.children.push(self.tree.clone());
        opened
    }

    /// Has `entity` the children that were the instance's own, or, when there
    /// were none, its place and the rest of it?
    fn has_its_own(&self, entity: &Entity) -> bool {
        let own = &self.closed.children;
        match own.is_empty() {
            true => bare(entity) == bare(&self.closed),
            false => own.iter().all(|c| entity.children.contains(c)),
        }
    }

    /// Has it, under a root with the name of the parts', one of them (or
    /// nothing: they were taken out)?
    fn has_the_parts(&self, entity: &Entity) -> bool {
        let own = &self.closed.children;
        let mut roots = entity.children.iter();
        roots.any(|e| {
            e.name == self.tree.name
                && !own.contains(e)
                && (e.children.is_empty() || self.has_a_part(e))
        })
    }

    /// Has `e` a child with the name of one of the parts under the root?
    fn has_a_part(&self, e: &Entity) -> bool {
        let part = |c: &Entity| self.tree.children.iter().any(|t| t.name == c.name);
        e.children.iter().any(part)
    }

    /// Is an entity with its parts at the name path it was opened at?
    fn is_at_home(&self, scene: &Scene) -> bool {
        let mut found = false;
        scene.walk(|path, e| {
            found |= e.name == self.closed.name
                && has_part(e, &self.tree.name)
                && scene.draw_name(path).as_ref() == Some(&self.name);
        });
        found
    }

    /// Which child of `entity` the parts are: the instance's own children may
    /// have come and gone, one with the name of the parts' root too.
    fn parts_in(&self, entity: &Entity) -> Option<usize> {
        let tree = &self.tree;
        let own = |e: &Entity| self.closed.children.contains(e);
        let named = entity.children.iter().enumerate();
        let named: Vec<_> = named.filter(|(_, e)| e.name == tree.name).collect();
        if let [(at, e)] = named[..] {
            return (e == tree || !own(e)).then_some(at);
        }
        let mine = named.into_iter().filter(|(_, e)| *e == tree || !own(e));
        let best =
            mine.max_by_key(|(i, e)| (*e == tree, self.has_a_part(e), *i == self.at, Reverse(*i)));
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
        let of_model = |c: &Changed| {
            matches!(
                c,
                Changed::Model | Changed::Material | Changed::Tint | Changed::PaletteTint
            )
        };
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
/// it `mine` instead of `was`: with the material and the tints alone where that
/// is all there is.
fn say_model(
    o: &mut Override,
    mine: &Option<ModelComponent>,
    was: &Option<ModelComponent>,
    theirs: &Option<ModelComponent>,
) {
    if mine == theirs {
        o.palette_tint.clear();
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
            o.palette_tint.clear();
            if m.palette_tint != under.palette_tint {
                o.palette_tint.clone_from(&m.palette_tint);
            }
        }
        (Some(m), Some(under), _) | (Some(m), None, Some(under)) if like(m, under) => {
            let was = was.as_ref();
            if was.is_none_or(|w| w.material != m.material) {
                o.material = m.material.clone().filter(|_| m.material != under.material);
            }
            if was.is_none_or(|w| w.tint != m.tint) {
                o.tint = m.tint.filter(|_| m.tint != under.tint);
            }
            if was.is_none_or(|w| w.palette_tint != m.palette_tint) {
                o.palette_tint.clear();
                if m.palette_tint != under.palette_tint {
                    o.palette_tint.clone_from(&m.palette_tint);
                }
            }
        }
        _ => {
            o.palette_tint.clear();
            (o.model, o.material, o.tint) = (Some(swap(mine)), None, None);
        }
    }
}
