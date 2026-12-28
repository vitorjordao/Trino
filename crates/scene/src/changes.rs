//! What an instance changes in its prefab, one thing at a time (issue #334,
//! ADR 0103): listed, taken back, given to the prefab. And the other way
//! round: an instance in the place of an entity that is almost its prefab,
//! the differences kept as overrides.

use std::collections::{BTreeSet, HashMap};

use crate::library::{Library, PrefabVariant};
use crate::prefab::{
    BlockOverride, Override, Prefab, PrefabInstance, Swap, TransformOverride, apply_overrides,
    find_by_name_path_ref,
};
use crate::{Entity, PropField, PropsComponent, Scene, Transform};

/// One thing an instance changes ([`PrefabInstance::changes`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Change {
    /// Which of the instance's overrides says it.
    pub at: usize,
    /// The part it is about, as in [`Override::target`].
    pub target: String,
    pub what: Changed,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Changed {
    /// The whole model, the material and the tint over it included.
    Model,
    Material,
    Tint,
    Visible,
    Position,
    Rotation,
    Scale,
    Shadow,
    Collider,
    Light,
    /// A value of the part's first block, by its key.
    Prop(String),
    Enabled {
        kind: String,
        nth: usize,
    },
    /// A value of the `nth` block of `kind`.
    Field {
        kind: String,
        nth: usize,
        key: String,
    },
    /// The part is not in the instance.
    Removed,
    /// An entity the instance has under the part: which of them, and its name.
    Added {
        nth: usize,
        name: String,
    },
}

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let block = |kind: &str, nth: &usize| crate::props::block_label(kind, *nth);
        f.write_str(match self {
            Changed::Model => "model",
            Changed::Material => "material",
            Changed::Tint => "tint",
            Changed::Visible => "visibility",
            Changed::Position => "position",
            Changed::Rotation => "rotation",
            Changed::Scale => "scale",
            Changed::Shadow => "shadow",
            Changed::Collider => "collider",
            Changed::Light => "light",
            Changed::Removed => "removed",
            Changed::Prop(key) => return write!(f, "{key}"),
            Changed::Enabled { kind, nth } => return write!(f, "{} on or off", block(kind, nth)),
            Changed::Field { kind, nth, key } => {
                return write!(f, "{}: {key}", block(kind, nth));
            }
            Changed::Added { name, .. } => return write!(f, "added {name}"),
        })
    }
}

impl std::fmt::Display for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.target.as_str() {
            "" => write!(f, "{}", self.what),
            part => write!(f, "{part}: {}", self.what),
        }
    }
}

/// Take the field `key` out of `fields`, as often as it is there.
fn pull(fields: &mut Vec<PropField>, key: &str) -> Vec<PropField> {
    fields.extract_if(.., |f| f.key == key).collect()
}

/// The value of the last one with its key.
fn put(fields: &mut Vec<PropField>, new: PropField) {
    match fields.iter_mut().find(|f| f.key == new.key) {
        Some(f) => *f = new,
        None => fields.push(new),
    }
}

fn set<T>(slot: &mut Option<T>, new: Option<T>) {
    if new.is_some() {
        *slot = new;
    }
}

impl Override {
    /// Each thing it changes.
    pub fn changes(&self) -> Vec<Changed> {
        // (Whole, so that a new kind of change does not compile until it is
        // decided here.)
        let Override {
            target: _,
            material,
            tint,
            visible,
            props,
            blocks,
            transform,
            shadow,
            collider,
            model,
            light,
            removed,
            added,
        } = self;
        let TransformOverride {
            pos,
            rot,
            quat,
            scale,
        } = transform;
        let own = model.is_none();
        let single = [
            (*removed, Changed::Removed),
            (!own, Changed::Model),
            (own && material.is_some(), Changed::Material),
            (own && tint.is_some(), Changed::Tint),
            (visible.is_some(), Changed::Visible),
            (pos.is_some(), Changed::Position),
            (rot.is_some() || quat.is_some(), Changed::Rotation),
            (scale.is_some(), Changed::Scale),
            (shadow.is_some(), Changed::Shadow),
            (collider.is_some(), Changed::Collider),
            (light.is_some(), Changed::Light),
        ];
        let mut out: Vec<Changed> = Vec::new();
        out.extend(single.into_iter().filter(|(is, _)| *is).map(|(_, c)| c));
        out.extend(props.iter().map(|f| Changed::Prop(f.key.clone())));
        for b in blocks {
            let (kind, nth) = (&b.kind, b.nth);
            out.extend(b.enabled.map(|_| Changed::Enabled {
                kind: kind.clone(),
                nth,
            }));
            out.extend(b.fields.iter().map(|f| Changed::Field {
                kind: kind.clone(),
                nth,
                key: f.key.clone(),
            }));
        }
        out.extend(added.iter().enumerate().map(|(nth, e)| Changed::Added {
            nth,
            name: e.name.clone(),
        }));
        out
    }

    /// Take `what` out of it, as an override of its own (empty when it is not
    /// there).
    pub fn take(&mut self, what: &Changed) -> Override {
        let mut out = Override {
            target: self.target.clone(),
            ..Override::default()
        };
        match what {
            Changed::Model => {
                out.model = self.model.take();
                (out.material, out.tint) = (self.material.take(), self.tint.take());
            }
            Changed::Material => out.material = self.material.take(),
            Changed::Tint => out.tint = self.tint.take(),
            Changed::Visible => out.visible = self.visible.take(),
            Changed::Position => out.transform.pos = self.transform.pos.take(),
            Changed::Rotation => {
                out.transform.rot = self.transform.rot.take();
                out.transform.quat = self.transform.quat.take();
            }
            Changed::Scale => out.transform.scale = self.transform.scale.take(),
            Changed::Shadow => out.shadow = self.shadow.take(),
            Changed::Collider => out.collider = self.collider.take(),
            Changed::Light => out.light = self.light.take(),
            Changed::Prop(key) => out.props = pull(&mut self.props, key),
            Changed::Enabled { kind, nth } | Changed::Field { kind, nth, .. } => {
                for b in &mut self.blocks {
                    if (&b.kind, b.nth) != (kind, *nth) {
                        continue;
                    }
                    let mut taken = BlockOverride {
                        kind: kind.clone(),
                        nth: *nth,
                        ..BlockOverride::default()
                    };
                    match what {
                        Changed::Field { key, .. } => taken.fields = pull(&mut b.fields, key),
                        _ => taken.enabled = b.enabled.take(),
                    }
                    if !taken.is_empty() {
                        out.blocks.push(taken);
                    }
                }
                self.blocks.retain(|b| !b.is_empty());
            }
            Changed::Removed => out.removed = std::mem::take(&mut self.removed),
            Changed::Added { nth, name } => {
                if self.added.get(*nth).is_some_and(|e| e.name == *name) {
                    out.added.push(self.added.remove(*nth));
                }
            }
        }
        out
    }

    /// What `new` changes too, over what this one did. `first` is the kind of
    /// the part's first block: `props` and `blocks` may both name it.
    fn merge(&mut self, new: Override, first: Option<&str>) {
        let Override {
            target: _,
            material,
            tint,
            visible,
            props,
            blocks,
            transform,
            shadow,
            collider,
            model,
            light,
            removed,
            added,
        } = new;
        if model.is_some() {
            (self.model, self.material, self.tint) = (model, None, None);
        }
        set(&mut self.material, material);
        set(&mut self.tint, tint);
        set(&mut self.visible, visible);
        set(&mut self.shadow, shadow);
        set(&mut self.collider, collider);
        set(&mut self.light, light);
        set(&mut self.transform.pos, transform.pos);
        set(&mut self.transform.scale, transform.scale);
        if transform.rot.is_some() || transform.quat.is_some() {
            (self.transform.rot, self.transform.quat) = (transform.rot, transform.quat);
        }
        let is_first = |b: &BlockOverride| b.nth == 0 && Some(b.kind.as_str()) == first;
        for f in props {
            for b in self.blocks.iter_mut().filter(|b| is_first(b)) {
                b.fields.retain(|x| x.key != f.key);
            }
            put(&mut self.props, f);
        }
        for b in blocks {
            if is_first(&b) {
                let given = |x: &PropField| b.fields.iter().any(|f| f.key == x.key);
                self.props.retain(|x| !given(x));
            }
            let mine = self.blocks.iter_mut();
            let mut mine = mine.filter(|m| (&m.kind, m.nth) == (&b.kind, b.nth));
            match mine.next() {
                Some(m) => {
                    set(&mut m.enabled, b.enabled);
                    b.fields.into_iter().for_each(|f| put(&mut m.fields, f));
                }
                None => self.blocks.push(b),
            }
        }
        self.blocks.retain(|b| !b.is_empty());
        self.removed |= removed;
        self.added.extend(added);
    }
}

/// What of the name path `path` is below `up` (`""` for `up` itself), if it
/// is there.
fn below<'a>(path: &'a str, up: &str) -> Option<&'a str> {
    if up.is_empty() {
        return Some(path);
    }
    let rest = path.strip_prefix(up)?;
    match rest {
        "" => Some(rest),
        _ => rest.strip_prefix('/'),
    }
}

impl PrefabInstance {
    /// Each thing it changes in its prefab, in the order of its overrides.
    pub fn changes(&self) -> Vec<Change> {
        let of = |(at, o): (usize, &Override)| {
            let target = o.target.clone();
            let all = o.changes().into_iter();
            all.map(move |what| Change {
                at,
                target: target.clone(),
                what,
            })
        };
        self.overrides.iter().enumerate().flat_map(of).collect()
    }

    /// Take `change` (one of [`changes`](Self::changes), before anything else
    /// moves) out of the instance: dropped, it is the prefab's again.
    pub fn take(&mut self, change: &Change) -> Option<Override> {
        let o = self.overrides.get_mut(change.at)?;
        if o.target != change.target {
            return None;
        }
        let taken = o.take(&change.what);
        if o.is_empty() {
            self.overrides.remove(change.at);
        }
        (!taken.is_empty()).then_some(taken)
    }
}

/// Call `f` with every entity reference in `e` and under it, and whether an
/// instance in it says it of its own prefab's part: there, `./` is that
/// prefab's root.
fn each_ref(e: &mut Entity, nested: bool, f: &mut dyn FnMut(&mut String, bool)) {
    for field in e.blocks_mut().flat_map(|b| &mut b.fields) {
        field.value.each_ref_mut("", &mut |_, r| f(r, nested));
    }
    for o in e.prefab.iter_mut().flat_map(|i| &mut i.overrides) {
        each_ref_of(o, true, f);
    }
    for c in &mut e.children {
        each_ref(c, nested, f);
    }
}

fn each_ref_of(o: &mut Override, nested: bool, f: &mut dyn FnMut(&mut String, bool)) {
    let blocks = o.blocks.iter_mut().flat_map(|b| &mut b.fields);
    for field in o.props.iter_mut().chain(blocks) {
        field.value.each_ref_mut("", &mut |_, r| f(r, nested));
    }
    for a in &mut o.added {
        each_ref(a, nested, f);
    }
}

fn is_relative(r: &str) -> bool {
    r.is_empty() || r == "." || r.starts_with("./")
}

/// `r`, a name path of the scene, as the parts under `root` write it. `None`
/// when it is not under it.
fn relative(r: &str, root: &str) -> Option<String> {
    match below(r, root)? {
        "" => Some(".".into()),
        rest => Some(format!("./{rest}")),
    }
}

/// `r`, as the parts under `root` write it, as a name path of the scene.
fn absolute(r: &str, root: &str) -> String {
    match r.strip_prefix("./") {
        Some(rest) => format!("{root}/{rest}"),
        None if r == "." => root.to_string(),
        None => r.to_string(),
    }
}

/// `f` over a prefab's document as if it were a scene: the names its parts
/// give one another from its root (`./x`) are from the scene's root while it
/// runs, as the edits here read and write them.
pub fn prefab_as_scene<T>(document: &mut Scene, f: impl FnOnce(&mut Scene) -> T) -> T {
    let root = |s: &Scene| s.entities.first().map(|e| e.name.clone());
    if let Some(root) = root(document) {
        for e in &mut document.entities {
            each_ref(e, false, &mut |r, nested| {
                if !nested {
                    *r = absolute(r, &root);
                }
            });
        }
    }
    let out = f(document);
    if let Some(root) = root(document) {
        for e in &mut document.entities {
            each_ref(e, false, &mut |r, nested| {
                if !nested && let Some(short) = relative(r, &root) {
                    *r = short;
                }
            });
        }
    }
    out
}

/// What an edit of a prefab leaves to save.
#[derive(Clone, Debug, PartialEq)]
pub struct Given {
    /// The prefab's logical path, and what its file is to hold.
    pub prefab: String,
    pub content: Prefab,
    /// The parts that were not there to be changed.
    pub stale: Vec<String>,
    /// What of the changes means nothing to the prefab (a prop it does not
    /// have, another type), in words: it is not in the instance any more.
    pub unfit: Vec<String>,
}

impl Library {
    /// Put `prefab` in the library as `logical`, or in the place of the one
    /// there, and work out the variants that come from it.
    pub fn insert_prefab(&mut self, logical: impl Into<String>, prefab: Prefab) {
        let logical = logical.into();
        self.prefabs.insert(logical.clone(), prefab);
        self.derive_from(&logical);
    }

    /// `logical` changed, or is gone: work it out again, if it is a variant,
    /// and the variants that come from it.
    pub(crate) fn derive_from(&mut self, logical: &str) {
        self.variants.remove(logical);
        let mut of: HashMap<&str, Vec<&str>> = HashMap::new();
        for (name, p) in &self.prefabs {
            if let Some(base) = &p.base {
                of.entry(&base.path).or_default().push(name);
            }
        }
        let is_variant = |name: &str| self.prefabs.get(name).is_some_and(|p| p.base.is_some());
        let mut found = BTreeSet::new();
        let mut next = vec![logical];
        while let Some(name) = next.pop() {
            for variant in of.get(name).into_iter().flatten() {
                if found.insert(variant.to_string()) {
                    next.push(variant);
                }
            }
        }
        if is_variant(logical) {
            found.insert(logical.to_string());
        }
        self.derive(found.into_iter().collect());
    }

    /// Work out the tree of every variant from its base's. Call it after a
    /// change in `prefabs` made by hand ([`Library::load`],
    /// [`Library::reload_file`] and the edits here do it).
    pub fn derive_variants(&mut self) {
        self.variants.clear();
        let variants = self.prefabs.iter().filter(|(_, p)| p.base.is_some());
        self.derive(variants.map(|(name, _)| name.clone()).collect());
    }

    fn derive(&mut self, mut waiting: Vec<String>) {
        // A base before its variants, however many steps down.
        while !waiting.is_empty() {
            let (ready, rest): (Vec<_>, Vec<_>) = waiting.iter().cloned().partition(|name| {
                let base = self.prefabs[name].base.as_ref();
                base.is_none_or(|b| !waiting.contains(&b.path))
            });
            let stuck = ready.is_empty();
            for name in if stuck { &rest } else { &ready } {
                let (root, variant) = self.derived(name, stuck);
                self.variants.insert(name.clone(), variant);
                if let Some(p) = self.prefabs.get_mut(name) {
                    p.root = root;
                }
            }
            waiting = if stuck { Vec::new() } else { rest };
        }
    }

    fn derived(&self, name: &str, stuck: bool) -> (Entity, PrefabVariant) {
        let none = |why: String| {
            let variant = PrefabVariant {
                broken: Some(why),
                ..PrefabVariant::default()
            };
            (Entity::new(""), variant)
        };
        let Some(inst) = &self.prefabs[name].base else {
            return none("it is no variant".into());
        };
        if stuck {
            return none(format!("its base `{}` comes from it", inst.path));
        }
        let Some(base) = self.prefabs.get(&inst.path) else {
            return none(format!("its base `{}` is not a prefab here", inst.path));
        };
        if let Some(why) = self.broken(&inst.path) {
            return none(format!("its base `{}` can not be used: {why}", inst.path));
        }
        let mut variant = PrefabVariant::default();
        for o in &inst.overrides {
            variant.props.extend(o.props_problems(&base.root));
            variant.problems.extend(o.part_problems(&base.root));
        }
        let mut root = base.root.clone();
        let stale = apply_overrides(&mut root, &inst.overrides).into_iter();
        let stale = stale.map(|s| format!("override target `{s}` not found in `{}`", inst.path));
        variant.problems.extend(stale);
        (root, variant)
    }

    /// Why the prefab `logical`, a variant, has no tree.
    pub fn broken(&self, logical: &str) -> Option<&str> {
        self.variants.get(logical)?.broken.as_deref()
    }

    /// Give `changes`, taken from an instance, to the prefab `logical`: every
    /// instance has them. A variant keeps them as its own.
    fn give(&mut self, logical: &str, changes: Vec<Override>) -> Result<Given, String> {
        if let Some(why) = self.broken(logical) {
            return Err(format!("prefab `{logical}`: {why}"));
        }
        let unknown = || format!("unknown prefab `{logical}`");
        let prefab = self.prefabs.get(logical).ok_or_else(unknown)?;
        let mut content = prefab.clone();
        let unfit = changes.iter().flat_map(|c| c.problems(&prefab.root));
        let unfit = unfit.collect();
        let stale = match &mut content.base {
            None => apply_overrides(&mut content.root, &changes),
            Some(inst) => {
                let base = self.prefabs.get(&inst.path).ok_or_else(unknown)?;
                let mut stale = Vec::new();
                for c in changes {
                    let target = c.target.clone();
                    let there = find_by_name_path_ref(&prefab.root, &target).is_some();
                    if !there || !merge_into(inst, &base.root, c) {
                        stale.push(target);
                    }
                }
                stale
            }
        };
        self.insert_prefab(logical, content);
        Ok(Given {
            prefab: logical.to_string(),
            content: self.prefabs[logical].clone(),
            stale,
            unfit,
        })
    }

    /// Give one change of the instance at `path` to its prefab. The others
    /// stay on the instance, and it looks the same. One that means nothing to
    /// the prefab is an error with the reason, and stays where it is.
    pub fn apply_change_to_prefab(
        &mut self,
        scene: &mut Scene,
        path: &[usize],
        change: &Change,
    ) -> Result<Given, String> {
        let mut instance = instance_at(scene, path)?.clone();
        let gone = || format!("the instance does not change this any more ({change})");
        let mut taken = instance.take(change).ok_or_else(gone)?;
        self.as_its_own(
            scene,
            path,
            &instance.path,
            std::slice::from_mut(&mut taken),
        )?;
        let logical = &instance.path;
        let unknown = || format!("unknown prefab `{logical}`");
        let root = &self.prefabs.get(logical).ok_or_else(unknown)?.root;
        if find_by_name_path_ref(root, &taken.target).is_none() {
            return Err(format!("`{}` is not in `{logical}`", taken.target));
        }
        let unfit = taken.problems(root);
        if !unfit.is_empty() {
            return Err(unfit.join("; "));
        }
        if taken.removed {
            // What it said of the part and of what was under it goes too.
            let gone = |o: &Override| below(&o.target, &taken.target).is_some();
            instance.overrides.retain(|o| !gone(o));
        }
        let given = self.give(&instance.path, vec![taken])?;
        if let Some(i) = scene.get_mut(path).and_then(|e| e.prefab.as_mut()) {
            *i = instance;
        }
        Ok(given)
    }

    /// Give `inst` the tree `edited`: the one it [expands](Self::expand) to
    /// after somebody worked on it, its references from its root (`./x`). Only
    /// what differs is written; what `inst` says already stays, a stale
    /// change too, and a value put back to the prefab's follows it again.
    /// Says whether anything changed.
    ///
    /// What an instance can not have of its own is an error, and `inst` stays
    /// as it was. (Names of parts and their order are not looked at.)
    pub fn edit_instance(
        &self,
        inst: &mut PrefabInstance,
        edited: &Entity,
    ) -> Result<bool, String> {
        let (was, _) = self.expand(inst)?;
        let root = &self.prefabs[&inst.path].root;
        let refuse = |target: &str, lost: Vec<String>| {
            let part = if target.is_empty() {
                &root.name
            } else {
                target
            };
            Err(format!(
                "`{part}` can not have its own {} in an instance: change the prefab, or unpack",
                lost.join(", ")
            ))
        };
        let (changes, lost) = differences(edited, &was, "");
        if !lost.is_empty() {
            return refuse("", lost);
        }
        let mut new = inst.clone();
        for change in changes {
            let target = change.target.clone();
            // (A part of the prefab taken out and put in again would not
            // follow it any more.)
            if change.removed
                && own_part(inst, root, &target).is_some()
                && let Some(mine) = find_by_name_path_ref(edited, &target)
                && let Some(theirs) = find_by_name_path_ref(&was, &target)
            {
                return refuse(&target, differences(mine, theirs, "").1);
            }
            if change.removed
                && let Some(new) = renamed(edited, &was, &target)
                && own_part(inst, root, &target).is_some()
            {
                return Err(format!(
                    "`{target}` can not be called `{new}` in one instance: rename it in the prefab"
                ));
            }
            let what = change.changes();
            if !merge_into(&mut new, root, change) {
                return Err(format!("`{target}` is not in the prefab"));
            }
            for what in what {
                self.drop_if_same(&mut new, &target, &what);
            }
        }
        let changed = new != *inst;
        *inst = new;
        Ok(changed)
    }

    /// Open the instance at `path` in its scene: its parts are entities like
    /// any other, under it and after its own children, until
    /// [`close_instance`](Self::close_instance). What draws, saves or keeps a
    /// scene has to see it closed.
    pub fn open_instance(&self, scene: &mut Scene, path: &[usize]) -> Result<Opened, String> {
        let name = scene.draw_name(path).ok_or("no entity at that path")?;
        let (mut tree, _) = self.expand(instance_at(scene, path)?)?;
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
            tree,
            root,
        })
    }

    /// Close an instance [opened](Self::open_instance) in the scene: what was
    /// changed in its parts is what it changes in its prefab
    /// ([`edit_instance`](Self::edit_instance)). Says whether anything was.
    ///
    /// On an error the entity and its children are what they were when it was
    /// opened.
    pub fn close_instance(&self, scene: &mut Scene, opened: Opened) -> Result<bool, String> {
        let entity = scene.get_mut(&opened.path);
        let entity = entity.ok_or("no entity at that path")?;
        let changed = self.closed(entity, &opened);
        if changed.is_err() {
            *entity = opened.closed;
        }
        changed
    }

    fn closed(&self, entity: &mut Entity, opened: &Opened) -> Result<bool, String> {
        let Opened { tree, root, .. } = opened;
        let mut instance = opened.closed.prefab.clone().ok_or("not an instance")?;
        let is_it = |e: &Entity| e.name == tree.name;
        // (One of the instance's own children may have come or gone.)
        let at = match entity.children.get(opened.at) {
            Some(e) if is_it(e) => Some(opened.at),
            _ => entity.children.iter().rposition(is_it),
        };
        let mut edited = entity.children.remove(at.ok_or_else(|| {
            format!(
                "`{}` is the root of `{}`: it can not be removed or renamed in an instance",
                tree.name, instance.path
            )
        })?);
        let mut changed = false;
        if edited != *tree {
            each_ref(&mut edited, false, &mut |r, nested| {
                if !nested && let Some(short) = relative(r, root) {
                    *r = short;
                }
            });
            changed = self.edit_instance(&mut instance, &edited)?;
        }
        entity.prefab = Some(instance);
        Ok(changed)
    }

    /// Take `what` of the part `target` out of `inst` if the prefab has it so.
    fn drop_if_same(&self, inst: &mut PrefabInstance, target: &str, what: &Changed) {
        let changes = inst.changes().into_iter();
        for change in changes.filter(|c| c.target == target && c.what == *what) {
            let mut less = inst.clone();
            less.take(&change);
            if self.expand(&less).ok() == self.expand(inst).ok() {
                *inst = less;
                return;
            }
        }
    }

    /// Push the per-instance overrides of the instance at `path` into its
    /// prefab (Unity's *Apply overrides*): the prefab changes for every
    /// instance, this instance's overrides are cleared. Stale overrides
    /// (targets renamed away) are dropped and reported.
    pub fn apply_overrides_to_prefab(
        &mut self,
        scene: &mut Scene,
        path: &[usize],
    ) -> Result<Given, String> {
        let instance = instance_at(scene, path)?;
        let (logical, mut all) = (instance.path.clone(), instance.overrides.clone());
        if all.is_empty() {
            return Err("this instance has no overrides to apply".into());
        }
        self.as_its_own(scene, path, &logical, &mut all)?;
        let given = self.give(&logical, all)?;
        if let Some(i) = scene.get_mut(path).and_then(|e| e.prefab.as_mut()) {
            i.overrides.clear();
        }
        Ok(given)
    }

    /// The references in `changes` of the instance at `path`, as its prefab
    /// writes them. One to something outside the instance is an error: in the
    /// prefab it would point every instance at that one entity.
    fn as_its_own(
        &self,
        scene: &Scene,
        path: &[usize],
        prefab: &str,
        changes: &mut [Override],
    ) -> Result<(), String> {
        let unknown = || format!("unknown prefab `{prefab}`");
        let prefab = self.prefabs.get(prefab).ok_or_else(unknown)?;
        let name = scene.draw_name(path).ok_or("no entity at that path")?;
        let root = format!("{name}/{}", prefab.root.name);
        let mut outside = None;
        for o in changes {
            let target = o.target.clone();
            each_ref_of(o, false, &mut |r, nested| {
                if is_relative(r) {
                    return;
                }
                match relative(r, &root).filter(|_| !nested) {
                    Some(short) => *r = short,
                    None => _ = outside.get_or_insert((target.clone(), r.clone())),
                }
            });
        }
        match outside {
            None => Ok(()),
            Some((target, r)) => Err(format!(
                "`{}` refers to `{r}`, which is this scene's: the prefab can not name it, so \
                 the change stays on the instance",
                match target.as_str() {
                    "" => &prefab.root.name,
                    part => part,
                }
            )),
        }
    }

    /// Turn the instance at `path`, with what it changes, into a variant
    /// `logical` of its prefab (returned, for the caller to save), and into
    /// an instance of that.
    pub fn make_variant(
        &mut self,
        scene: &mut Scene,
        path: &[usize],
        logical: &str,
    ) -> Result<Prefab, String> {
        let mut base = instance_at(scene, path)?.clone();
        let old = base.path.clone();
        if let Some(why) = self.broken(&old) {
            return Err(format!("prefab `{old}`: {why}"));
        }
        if old == logical {
            return Err(format!("`{logical}` can not be a variant of itself"));
        }
        self.as_its_own(scene, path, &old, &mut base.overrides)?;
        self.insert_prefab(logical, Prefab::variant(base));
        if let Some(i) = scene.get_mut(path).and_then(|e| e.prefab.as_mut()) {
            *i = PrefabInstance::new(logical);
        }
        Ok(self.prefabs[logical].clone())
    }

    /// Does an instance of the prefab `logical` have one of `other` in it
    /// (`other` itself included)? Such a one inside `other` is a cycle.
    pub fn contains(&self, logical: &str, other: &str) -> bool {
        fn uses(lib: &Library, e: &Entity, other: &str, seen: &mut Vec<String>) -> bool {
            let mut inside = e.prefab.iter();
            inside.any(|i| {
                let mut added = i.overrides.iter().flat_map(|o| &o.added);
                reaches(lib, &i.path, other, seen) || added.any(|a| uses(lib, a, other, seen))
            }) || e.children.iter().any(|c| uses(lib, c, other, seen))
        }
        fn reaches(lib: &Library, logical: &str, other: &str, seen: &mut Vec<String>) -> bool {
            if logical == other {
                return true;
            }
            if seen.iter().any(|s| s == logical) {
                return false;
            }
            seen.push(logical.to_string());
            let Some(p) = lib.prefabs.get(logical) else {
                return false;
            };
            let base = p.base.as_ref();
            base.is_some_and(|b| reaches(lib, &b.path, other, seen))
                || uses(lib, &p.root, other, seen)
        }
        reaches(self, logical, other, &mut Vec::new())
    }
}

fn instance_at<'a>(scene: &'a Scene, path: &[usize]) -> Result<&'a PrefabInstance, String> {
    let entity = scene.get(path).ok_or("no entity at that path")?;
    let instance = entity.prefab.as_ref();
    instance.ok_or_else(|| "entity is not a prefab instance".into())
}

/// The part `target` of the prefab with the tree `root`, unless `inst` takes
/// it out.
fn own_part<'a>(inst: &PrefabInstance, root: &'a Entity, target: &str) -> Option<&'a Entity> {
    let mut gone = inst.overrides.iter().filter(|o| o.removed);
    let gone = gone.any(|o| !o.target.is_empty() && below(target, &o.target).is_some());
    find_by_name_path_ref(root, target).filter(|_| !gone)
}

/// `change`, of a part of a variant's tree, as the variant's own: `inst` is
/// its base with what it changes, `root` the base's tree. False when the part
/// is nowhere.
fn merge_into(inst: &mut PrefabInstance, root: &Entity, mut change: Override) -> bool {
    let target = change.target.clone();
    let Some(part) = own_part(inst, root, &target) else {
        // One the variant adds: the change goes in it.
        for o in &mut inst.overrides {
            let Some(rest) = below(&target, &o.target).filter(|r| !r.is_empty()) else {
                continue;
            };
            let (name, inner) = rest.split_once('/').unwrap_or((rest, ""));
            let Some(i) = o.added.iter().position(|a| a.name == name) else {
                continue;
            };
            if change.removed && inner.is_empty() {
                o.added.remove(i);
                inst.overrides.retain(|o| !o.is_empty());
                return true;
            }
            change.target = inner.into();
            return apply_overrides(&mut o.added[i], &[change]).is_empty();
        }
        return false;
    };
    let first = part.blocks().next().map(|b| b.kind.clone());
    if change.removed {
        let gone = |o: &Override| below(&o.target, &target).is_some();
        inst.overrides.retain(|o| target.is_empty() || !gone(o));
    }
    let same = inst.overrides.iter_mut().rfind(|o| o.target == target);
    match same {
        Some(o) => o.merge(change, first.as_deref()),
        None => inst.overrides.push(change),
    }
    true
}

/// An instance [opened](Library::open_instance) in its scene.
#[derive(Clone, Debug)]
#[must_use = "the scene has the instance unpacked until it is closed"]
pub struct Opened {
    /// The instance's entity, and which of its children the parts are.
    pub path: Vec<usize>,
    pub at: usize,
    /// The entity as it was.
    closed: Entity,
    /// The parts as they were opened, and the root's name path.
    tree: Entity,
    root: String,
}

/// The new name of the part `target` of `was`, when all `edited` does to it is
/// to call it something else.
fn renamed(edited: &Entity, was: &Entity, target: &str) -> Option<String> {
    let (parent, _) = target.rsplit_once('/').unwrap_or(("", target));
    let part = find_by_name_path_ref(was, target)?;
    let before = find_by_name_path_ref(was, parent)?;
    let now = find_by_name_path_ref(edited, parent)?;
    let new = |e: &&Entity| !before.children.iter().any(|b| b.name == e.name);
    let same = |e: &&Entity| {
        Entity {
            name: part.name.clone(),
            ..(*e).clone()
        } == *part
    };
    let it = now.children.iter().filter(new).find(same)?;
    Some(it.name.clone())
}

/// What putting an instance in an entity's place does
/// ([`Library::replace_with`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Replaced {
    /// The entity's name path.
    pub entity: String,
    /// What the instance changes in the prefab to be what the entity was.
    pub changes: Vec<Change>,
    /// What an instance can not have of its own: the prefab's is there now.
    pub lost: Vec<String>,
}

/// Where the references to an entity that becomes an instance lead.
struct Moved {
    /// It was an instance already: its prefab's root.
    was: Option<String>,
    /// The new prefab's root.
    root: String,
    /// The children that stay the entity's own.
    stay: Vec<String>,
}

impl Library {
    /// Put an instance of the prefab `logical` in the place of each entity at
    /// `paths` (one below another goes with it), where it is and with its
    /// name. With `keep`, what is different in the entity becomes the
    /// instance's overrides; without, the prefab is taken as it is, and the
    /// answer's `changes` are what that loses. References from the rest of
    /// the scene to what moved follow it.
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
        let prefab = prefab.ok_or_else(|| format!("unknown prefab `{logical}`"))?;
        let top = |p: &&Vec<usize>| !paths.iter().any(|q| q.len() < p.len() && p.starts_with(q));
        // First where everything goes, then each entity with its references
        // already there.
        let mut moved = HashMap::new();
        let mut trees = Vec::new();
        for path in paths.iter().filter(top) {
            let entity = scene.get(path).ok_or("no entity at that path")?;
            let name = scene.draw_name(path).ok_or("no entity at that path")?;
            let (tree, was) = match &entity.prefab {
                Some(i) => {
                    let (tree, _) = self.expand(i).map_err(|e| format!("{name}: {e}"))?;
                    let was = tree.name.clone();
                    (tree, Some(was))
                }
                None => (entity.clone(), None),
            };
            let ours = |c: &&Entity| prefab.root.children.iter().any(|p| p.name == c.name);
            let plain = was.is_none() && prefab.root.transform == Transform::default();
            // (An entity of the scene: easier to edit, and nothing that names
            // it has to change.)
            let stay = entity.children.iter().filter(|c| plain && !ours(c));
            let place = Moved {
                was,
                root: prefab.root.name.clone(),
                stay: stay.map(|c| c.name.clone()).collect(),
            };
            moved.insert(name.clone(), place);
            trees.push((path.clone(), name, tree));
        }
        let mut done = Vec::new();
        for (path, name, mut tree) in trees {
            let place = &moved[&name];
            let root = format!("{name}/{}", place.root);
            let mut own = Vec::new();
            // (Where the root stands is the prefab's to say.)
            tree.transform = prefab.root.transform;
            if place.was.is_none() {
                let stays = |c: &mut Entity| place.stay.contains(&c.name);
                own = tree.children.extract_if(.., stays).collect();
                tree.visible = prefab.root.visible; // The instance's own is it.
            }
            each_ref(&mut tree, false, &mut |r, nested| {
                if nested || is_relative(r) {
                    return; // (An instance's own, from its root as before.)
                }
                let to = follow(r, &moved);
                *r = relative(&to, &root).unwrap_or(to);
            });
            let (overrides, lost) = differences(&tree, &prefab.root, "");
            let mut instance = PrefabInstance {
                path: logical.to_string(),
                overrides,
            };
            let lost = lost.into_iter().map(|l| format!("{name}: {l}"));
            done.push(Replaced {
                entity: name.clone(),
                changes: instance.changes(),
                lost: lost.collect(),
            });
            if !keep {
                instance.overrides.clear();
            }
            let Some(entity) = scene.get_mut(&path) else {
                continue;
            };
            if place.was.is_none() {
                *entity = Entity {
                    transform: entity.transform,
                    visible: entity.visible,
                    children: own,
                    ..Entity::new(entity.name.clone())
                };
            }
            entity.prefab = Some(instance);
        }
        for e in &mut scene.entities {
            each_ref(e, false, &mut |r, _| {
                if !is_relative(r) {
                    *r = follow(r, &moved);
                }
            });
        }
        Ok(done)
    }
}

/// Where the name path `r` leads when the entities in `moved` are instances.
fn follow(r: &str, moved: &HashMap<String, Moved>) -> String {
    let ends = r.match_indices('/').map(|(at, _)| at).chain([r.len()]);
    for at in ends {
        let (name, Some(m)) = (&r[..at], moved.get(&r[..at])) else {
            continue;
        };
        let rest = r[at..].trim_start_matches('/');
        let (first, _) = rest.split_once('/').unwrap_or((rest, ""));
        return match &m.was {
            Some(was) if first == was => format!("{name}/{}{}", m.root, &rest[was.len()..]),
            Some(_) => r.to_string(),
            None if m.stay.iter().any(|s| s == first) => r.to_string(),
            None if rest.is_empty() => format!("{name}/{}", m.root),
            None => format!("{name}/{}/{rest}", m.root),
        };
    }
    r.to_string()
}

/// Did somebody ask for the same bits? (`NaN` included: a difference that can
/// not be told is none.)
fn same3(a: [f32; 3], b: [f32; 3]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

/// What an instance changes in the part `theirs` (at `target` in its prefab)
/// to have `mine` there, and what no override says.
fn differences(mine: &Entity, theirs: &Entity, target: &str) -> (Vec<Override>, Vec<String>) {
    // (Whole, so that a new field does not compile until it is decided here.)
    let Entity {
        name: _,
        transform,
        visible,
        tags,
        sprite,
        model,
        prefab,
        collider,
        sound,
        vis,
        shadow,
        glow,
        light,
        particles,
        camera,
        character,
        outline,
        anim_graph,
        props: _,
        blocks: _,
        platforms,
        children,
    } = mine;
    let mut o = Override {
        target: target.to_string(),
        ..Override::default()
    };
    let mut lost = Vec::new();
    let whole = [
        ("tags", *tags == theirs.tags),
        ("sprite", *sprite == theirs.sprite),
        ("prefab", *prefab == theirs.prefab),
        ("sound", *sound == theirs.sound),
        ("cell or portal", *vis == theirs.vis),
        ("glow", *glow == theirs.glow),
        ("particles", *particles == theirs.particles),
        ("camera", *camera == theirs.camera),
        ("character", *character == theirs.character),
        ("outline", *outline == theirs.outline),
        ("animation graph", *anim_graph == theirs.anim_graph),
        ("platforms", *platforms == theirs.platforms),
    ];
    lost.extend(
        whole
            .iter()
            .filter(|(_, same)| !same)
            .map(|(w, _)| w.to_string()),
    );
    let (was, t) = (theirs.transform, &mut o.transform);
    t.pos = (!same3(transform.pos, was.pos)).then_some(transform.pos);
    t.scale = (!same3(transform.scale, was.scale)).then_some(transform.scale);
    if !same3(transform.rot, was.rot) || transform.quat != was.quat {
        t.set_rotation(transform);
    }
    o.visible = (*visible != theirs.visible).then_some(*visible);
    if model != &theirs.model {
        // The material and the tint alone, where that is all there is.
        if let (Some(m), Some(was)) = (model, &theirs.model) {
            let mut like = was.clone();
            (like.material, like.tint) = (m.material.clone(), m.tint);
            let said = |new: bool, had: bool| new || !had;
            if like == *m
                && said(m.material.is_some(), was.material.is_some())
                && said(m.tint.is_some(), was.tint.is_some())
            {
                o.material = m.material.clone().filter(|_| m.material != was.material);
                o.tint = m.tint.filter(|_| m.tint != was.tint);
            }
        }
        if o.material.is_none() && o.tint.is_none() {
            o.model = Some(swap(model));
        }
    }
    if collider != &theirs.collider {
        o.collider = Some(swap(collider));
    }
    if light != &theirs.light {
        o.light = Some(swap(light));
    }
    if shadow != &theirs.shadow {
        o.shadow = *shadow;
        lost.extend(shadow.is_none().then(|| "shadow".to_string()));
    }
    if !block_differences(mine, theirs, &mut o) {
        lost.push("props".into());
    }
    // Children by name, the way an override finds them: the first of a name.
    let mut out = Vec::new();
    let mut taken = vec![false; children.len()];
    let mut new = Vec::new();
    for (i, c) in theirs.children.iter().enumerate() {
        let nth = theirs.children[..i].iter().filter(|x| x.name == c.name);
        let nth = nth.count();
        let mut same = (0..children.len()).filter(|j| children[*j].name == c.name);
        let at = same.nth(nth);
        if let Some(j) = at {
            taken[j] = true;
        }
        let their = match target {
            "" => c.name.clone(),
            _ => format!("{target}/{}", c.name),
        };
        let part = at.map(|j| (&children[j], differences(&children[j], c, &their)));
        match part {
            Some((_, (diff, gone))) if diff.is_empty() && gone.is_empty() => {}
            _ if nth > 0 || c.name.is_empty() || c.name.contains('/') => {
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
                new.extend(other.map(|(mine, _)| mine.clone()));
            }
        }
    }
    let rest = children.iter().zip(&taken).filter(|(_, taken)| !**taken);
    o.added = new;
    o.added.extend(rest.map(|(c, _)| c.clone()));
    if !o.is_empty() {
        out.insert(0, o);
    }
    (out, lost)
}

fn swap<T: Clone>(new: &Option<T>) -> Swap<T> {
    match new {
        Some(new) => Swap::Replace(new.clone()),
        None => Swap::Remove,
    }
}

/// The values and the switches of `mine`'s blocks where `theirs` has others.
/// False when they are not the same blocks with the same keys.
fn block_differences(mine: &Entity, theirs: &Entity, o: &mut Override) -> bool {
    let (ours, those): (Vec<&PropsComponent>, Vec<&PropsComponent>) =
        (mine.blocks().collect(), theirs.blocks().collect());
    let alike = |a: &PropsComponent, b: &PropsComponent| {
        let key = |f: &PropField| (f.key.clone(), f.value.ty());
        a.kind == b.kind && a.fields.iter().map(key).eq(b.fields.iter().map(key))
    };
    if ours.len() != those.len() || !ours.iter().zip(&those).all(|(a, b)| alike(a, b)) {
        return false;
    }
    let many = ours.len() > 1;
    for ((nth, a), b) in crate::props::numbered(ours.iter().copied()).zip(&those) {
        let fields = a.fields.iter().zip(&b.fields);
        let fields = fields.filter(|(x, y)| x.value != y.value);
        let fields: Vec<PropField> = fields.map(|(x, _)| x.clone()).collect();
        let enabled = (a.enabled != b.enabled).then_some(a.enabled);
        if !many && enabled.is_none() {
            o.props = fields;
        } else if enabled.is_some() || !fields.is_empty() {
            o.blocks.push(BlockOverride {
                kind: a.kind.clone(),
                nth,
                enabled,
                fields,
            });
        }
    }
    true
}
