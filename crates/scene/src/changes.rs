//! What an instance changes in its prefab, one thing at a time (issue #334,
//! ADR 0103): listed, taken back, given to the prefab. And the other way
//! round: an instance in the place of an entity that is almost its prefab,
//! the differences kept as overrides.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::library::{Library, PrefabVariant};
use crate::platform::{on, once};
use crate::prefab::{
    BlockOverride, Override, Prefab, PrefabInstance, Swap, TransformOverride, apply_overrides,
    find_by_name_path_ref,
};
use crate::{
    Entity, ModelComponent, PropField, PropsComponent, Scene, Target, authored, resolve_for,
};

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
    /// `static` (issue #381).
    Static,
    Merge,
    Decal,
    Paint,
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
    /// Its `palette_tint`.
    PaletteTint,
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
            Changed::Static => "static",
            Changed::Merge => "merge",
            Changed::Decal => "decal",
            Changed::Paint => "paint",
            Changed::PaletteTint => "palette tint",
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
            fixed,
            merge,
            decal,
            paint,
            palette_tint,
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
            (fixed.is_some(), Changed::Static),
            (merge.is_some(), Changed::Merge),
            (decal.is_some(), Changed::Decal),
            (paint.is_some(), Changed::Paint),
            (*removed, Changed::Removed),
            (!own, Changed::Model),
            (own && material.is_some(), Changed::Material),
            (own && tint.is_some(), Changed::Tint),
            (own && !palette_tint.is_empty(), Changed::PaletteTint),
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
                out.palette_tint = std::mem::take(&mut self.palette_tint);
            }
            Changed::Material => out.material = self.material.take(),
            Changed::Tint => out.tint = self.tint.take(),
            Changed::PaletteTint => out.palette_tint = std::mem::take(&mut self.palette_tint),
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
            Changed::Static => out.fixed = self.fixed.take(),
            Changed::Merge => out.merge = self.merge.take(),
            Changed::Decal => out.decal = self.decal.take(),
            Changed::Paint => out.paint = self.paint.take(),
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

    /// [`take`](Self::take), whichever way it says it: a value of the part's
    /// first block (of the kind `first`) is in `props` or in `blocks`.
    pub(crate) fn take_either(&mut self, what: &Changed, first: Option<&str>) -> Override {
        let mut out = self.take(what);
        let other = match (what, first) {
            (Changed::Prop(key), Some(kind)) => Changed::Field {
                kind: kind.to_string(),
                nth: 0,
                key: key.clone(),
            },
            (Changed::Field { kind, nth: 0, key }, Some(first)) if kind == first => {
                Changed::Prop(key.clone())
            }
            _ => return out,
        };
        let more = self.take(&other);
        if out.is_empty() {
            out = more;
        }
        out
    }

    /// What `new` changes too, over what this one did. `first` is the kind of
    /// the part's first block: `props` and `blocks` may both name it.
    pub(crate) fn merge(&mut self, new: Override, first: Option<&str>) {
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
            fixed,
            merge,
            decal,
            paint,
            palette_tint,
            removed,
            added,
        } = new;
        if model.is_some() {
            (self.model, self.material, self.tint) = (model, None, None);
            self.palette_tint.clear();
        }
        if !palette_tint.is_empty() {
            self.palette_tint = palette_tint;
        }
        set(&mut self.material, material);
        set(&mut self.tint, tint);
        set(&mut self.visible, visible);
        set(&mut self.shadow, shadow);
        set(&mut self.collider, collider);
        set(&mut self.light, light);
        set(&mut self.fixed, fixed);
        set(&mut self.merge, merge);
        set(&mut self.decal, decal);
        set(&mut self.paint, paint);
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

    /// What of it does something in the prefab with the tree `root`, and what
    /// is wrong with the rest.
    fn fit(mut self, root: &Entity) -> (Override, Vec<String>) {
        if self.problems(root).is_empty() {
            return (self, Vec::new());
        }
        let first = find_by_name_path_ref(root, &self.target).and_then(first_kind);
        let mut fit = Override {
            target: self.target.clone(),
            added: std::mem::take(&mut self.added),
            ..Override::default()
        };
        let mut unfit = Vec::new();
        for what in self.changes() {
            let mut one = self.take(&what);
            let wrong = one.problems(root);
            if !wrong.is_empty() {
                // (A model taken out is taken out, whatever is said over it.)
                (one.material, one.tint) = (None, None);
                one.palette_tint.clear();
                unfit.extend(wrong);
            }
            if one.problems(root).is_empty() {
                fit.merge(one, first);
            }
        }
        (fit, unfit)
    }

    /// Taking out what `part`, the prefab's, has not is nothing to say.
    fn settle(&mut self, part: &Entity) {
        fn moot<T>(change: &mut Option<Swap<T>>, own: &Option<T>) {
            if matches!(change, Some(Swap::Remove)) && own.is_none() {
                *change = None;
            }
        }
        moot(&mut self.model, &part.model);
        moot(&mut self.collider, &part.collider);
        moot(&mut self.light, &part.light);
        moot(&mut self.decal, &part.decal);
    }
}

/// `changes` with one override for each part, and of those what does something
/// in the prefab with the tree `root`; then the parts it does not have, and
/// what is wrong with the rest.
pub(crate) fn fitting(
    changes: Vec<Override>,
    root: &Entity,
) -> (Vec<Override>, Vec<String>, Vec<String>) {
    let mut at: HashMap<String, usize> = HashMap::new();
    let (mut joined, mut stale) = (Vec::<Override>::new(), Vec::new());
    for o in changes {
        let target = target_path(&o.target);
        let Some(part) = find_by_name_path_ref(root, &target) else {
            stale.push(o.target);
            continue;
        };
        let i = *at.entry(target).or_insert(joined.len());
        if i == joined.len() {
            joined.push(Override {
                target: o.target.clone(),
                ..Override::default()
            });
        }
        joined[i].merge(o, first_kind(part));
    }
    let mut unfit = Vec::new();
    let fit = joined.into_iter().filter_map(|o| {
        let (o, wrong) = o.fit(root);
        unfit.extend(wrong);
        (!o.is_empty()).then_some(o)
    });
    (fit.collect(), stale, unfit)
}

/// The names of the part `target`, one by one. (`arm/lamp/` is one more way to
/// write `arm/lamp`.)
fn names(target: &str) -> impl Iterator<Item = &str> {
    target.split('/').filter(|s| !s.is_empty())
}

/// A target as the name path of the part it finds.
pub(crate) fn target_path(target: &str) -> String {
    names(target).collect::<Vec<_>>().join("/")
}

/// Do the two targets find the same part?
fn same_part(a: &str, b: &str) -> bool {
    names(a).eq(names(b))
}

/// Is `target` the part `up`, or under it?
fn is_under(target: &str, up: &str) -> bool {
    let mut target = names(target);
    names(up).all(|n| target.next() == Some(n))
}

/// Equal, or with a `NaN` in the same places: a difference that can not be
/// told is none.
pub(crate) fn same<T: PartialEq + std::fmt::Debug>(a: &T, b: &T) -> bool {
    a == b || format!("{a:?}") == format!("{b:?}")
}

/// Where a name path from the root of a prefab leads in an instance of it.
enum Whose<'a> {
    /// To this part of the prefab.
    Part(&'a Entity),
    /// To an entity the instance adds, the `nth` of its override `at`, or to
    /// `rest` under that one.
    Added { at: usize, nth: usize, rest: String },
}

/// The overrides of an instance, found by the part they are of.
struct Said {
    all: Vec<Option<Override>>,
    /// Name path of a part -> which of them are of it.
    of: BTreeMap<String, Vec<usize>>,
}

impl Said {
    fn new(overrides: Vec<Override>) -> Said {
        let mut of: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, o) in overrides.iter().enumerate() {
            of.entry(target_path(&o.target)).or_default().push(i);
        }
        let all = overrides.into_iter().map(Some).collect();
        Said { all, of }
    }

    fn of(&self, part: &str) -> impl Iterator<Item = (usize, &Override)> {
        let at = self.of.get(part).into_iter().flatten();
        at.filter_map(|at| Some((*at, self.all[*at].as_ref()?)))
    }

    /// Whose the entity `path` is, in an instance of the prefab with the tree
    /// `root`. `None` when there is none, or a part that no override can name.
    fn whose<'a>(&self, root: &'a Entity, path: &str) -> Option<Whose<'a>> {
        let (mut part, mut here) = (root, String::new());
        let mut left = names(path);
        while let Some(name) = left.next() {
            let there = child_path(&here, name);
            let mut called = part.children.iter().filter(|c| c.name == name);
            match called.next() {
                Some(c) if !self.of(&there).any(|(_, o)| o.removed) => {
                    (part, here) = (c, there);
                    continue;
                }
                // (The second of two parts with the name is found by it now.)
                Some(_) if called.next().is_some() => return None,
                _ => {}
            }
            let rest = left.collect::<Vec<_>>().join("/");
            let (at, nth) = self.of(&here).find_map(|(at, o)| {
                let nth = o.added.iter().position(|a| a.name == name)?;
                Some((at, nth))
            })?;
            return Some(Whose::Added { at, nth, rest });
        }
        Some(Whose::Part(part))
    }

    /// `change`, of a part of a variant's tree, as the variant's own: these are
    /// what it changes in its base, whose tree is `root`. False when the part
    /// is nowhere.
    fn merge(&mut self, root: &Entity, mut change: Override) -> bool {
        let target = target_path(&change.target);
        let part = match self.whose(root, &target) {
            None => return false,
            Some(Whose::Part(part)) => part,
            // One the variant adds: the change goes in it.
            Some(Whose::Added { at, nth, rest }) => {
                let Some(o) = &mut self.all[at] else {
                    return false;
                };
                if change.removed && rest.is_empty() {
                    o.added.remove(nth);
                    if o.is_empty() {
                        self.all[at] = None;
                    }
                    return true;
                }
                change.target = rest;
                return apply_overrides(&mut o.added[nth], &[change]).is_empty();
            }
        };
        if change.removed {
            let gone = |up: &String, _: &mut Vec<usize>| is_under(up, &target);
            // (`0` is the character after `/`: all under it is before that.)
            let under = target.clone()..format!("{target}0");
            for (_, all) in self.of.extract_if(under, gone) {
                all.into_iter().for_each(|at| self.all[at] = None);
            }
        }
        // All that is said of the part in one: an older one would show where
        // the new one says nothing any more.
        let mut one = Override {
            target: target.clone(),
            ..Override::default()
        };
        let of_it = self.of.remove(&target).unwrap_or_default();
        let mut said: Vec<Override> = Vec::new();
        said.extend(of_it.iter().filter_map(|at| self.all[*at].take()));
        for o in said.into_iter().chain([change]) {
            one.merge(o, first_kind(part));
        }
        one.settle(part);
        if !one.is_empty() {
            let at = of_it.first().copied().unwrap_or(self.all.len());
            self.all.resize_with(self.all.len().max(at + 1), || None);
            self.all[at] = Some(one);
            self.of.insert(target, vec![at]);
        }
        true
    }
}

/// What of the name path `path` is below `up` (`""` for `up` itself), if it
/// is there.
pub(crate) fn below<'a>(path: &'a str, up: &str) -> Option<&'a str> {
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

    /// [`take`](Self::take) `change`, and what else it says of the same thing:
    /// the older of two would show when the newer is gone. `first` is the kind
    /// of the part's first block.
    fn take_all(&mut self, change: &Change, first: Option<&str>) -> Option<Override> {
        let mut what = change.what.clone();
        let of = |o: &Override| same_part(&o.target, &change.target);
        let said = self.overrides.get(change.at).filter(|o| of(o))?;
        if !said.changes().contains(&what) {
            return None;
        }
        let same = |other: &Changed| match (&what, other) {
            (Changed::Removed | Changed::Added { .. }, _) => false,
            (Changed::Model, Changed::Material | Changed::Tint | Changed::PaletteTint) => true,
            (Changed::Material | Changed::Tint | Changed::PaletteTint, Changed::Model) => true,
            (
                Changed::Prop(key),
                Changed::Field {
                    kind,
                    nth: 0,
                    key: k,
                },
            )
            | (
                Changed::Field {
                    kind,
                    nth: 0,
                    key: k,
                },
                Changed::Prop(key),
            ) => Some(kind.as_str()) == first && k == key,
            (what, other) => what == other,
        };
        let whats = self.overrides.iter().filter(|o| of(o));
        let whats = whats.flat_map(Override::changes);
        if whats.filter(same).count() <= 1 {
            return self.take(change);
        }
        // Said as often as that: as the one override that does what all do.
        let mut one = Override {
            target: change.target.clone(),
            ..Override::default()
        };
        let at = self.overrides[..change.at]
            .iter()
            .filter(|o| !of(o))
            .count();
        for o in self.overrides.extract_if(.., |o| of(o)) {
            one.merge(o, first);
        }
        let look = matches!(
            what,
            Changed::Material | Changed::Tint | Changed::PaletteTint
        );
        if one.model.is_some() && look {
            what = Changed::Model;
        }
        let taken = one.take_either(&what, first);
        if !one.is_empty() {
            self.overrides.insert(at, one);
        }
        (!taken.is_empty()).then_some(taken)
    }
}

/// Call `f` with every entity reference in `e` and under it, and whether an
/// instance in it says it of its own prefab's part: there, `./` is that
/// prefab's root.
pub(crate) fn each_ref(e: &mut Entity, nested: bool, f: &mut dyn FnMut(&mut String, bool)) {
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

pub(crate) fn is_relative(r: &str) -> bool {
    r.is_empty() || r == "." || r.starts_with("./")
}

/// `r`, a name path of the scene, as the parts under `root` write it. `None`
/// when it is not under it.
pub(crate) fn relative(r: &str, root: &str) -> Option<String> {
    match below(r, root)? {
        "" => Some(".".into()),
        rest => Some(format!("./{rest}")),
    }
}

/// `r`, as the parts under `root` write it, as a name path of the scene.
pub(crate) fn absolute(r: &str, root: &str) -> String {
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
    /// have, another type), in words: it is in neither of the two any more.
    pub unfit: Vec<String>,
    /// What stays on the instance after all, in words: a change of a part that
    /// no override of the prefab, a variant, can name.
    pub kept: Vec<String>,
    /// What a bake says now and did not, in its words: of any other instance of
    /// the prefab (the names are from its root), of another prefab of the
    /// library that comes from it or has one in it (``in `prefabs/x`: `` comes
    /// first, and the names are from that one's root), of this scene. A part
    /// that names one that was hidden or taken out, a portal to a cell of this
    /// scene, the same thing taken out in two places.
    pub breaks: Vec<String>,
}

/// The name of an instance that stands for any.
const ANY: &str = "\u{1}";

/// What a bake says on a platform.
type Told = (Target, String);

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
            // (With none, what is left is in a circle, or comes from one.)
            let stuck = ready.is_empty();
            let (now, later) = match stuck {
                true => rest
                    .into_iter()
                    .partition(|name| self.comes_from(name, name)),
                false => (ready, rest),
            };
            for name in &now {
                let (root, variant) = self.derived(name, stuck);
                self.variants.insert(name.clone(), variant);
                if let Some(p) = self.prefabs.get_mut(name) {
                    p.root = root;
                }
            }
            waiting = later;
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

    /// What the prefab `logical` is with `changes`, taken from an instance:
    /// every instance has them. A variant keeps them as its own. The second is
    /// what it has no place for.
    fn given(
        &self,
        logical: &str,
        changes: Vec<Override>,
    ) -> Result<(Given, Vec<Override>), String> {
        if let Some(why) = self.broken(logical) {
            return Err(format!("prefab `{logical}`: {why}"));
        }
        self.no_circle(logical, &changes)?;
        let unknown = || format!("unknown prefab `{logical}`");
        let prefab = self.prefabs.get(logical).ok_or_else(unknown)?;
        let mut content = prefab.clone();
        let (mut changes, stale, unfit) = fitting(changes, &prefab.root);
        let mut kept: Vec<Override> = Vec::new();
        match &mut content.base {
            None => drop(apply_overrides(&mut content.root, &changes)),
            Some(inst) => {
                let base = self.prefabs.get(&inst.path).ok_or_else(unknown)?;
                // (What is said of a part that one of them removes goes too.)
                changes.sort_by_key(|c| (c.removed, Reverse(c.target.len())));
                let gone: Vec<_> = changes.iter().filter(|c| c.removed).cloned().collect();
                let mut said = Said::new(std::mem::take(&mut inst.overrides));
                for c in changes {
                    let whole = c.clone();
                    if !said.merge(&base.root, c) {
                        kept.push(whole);
                    }
                }
                inst.overrides = said.all.into_iter().flatten().collect();
                // (Nor does it stay: it would be of the next part of that name.)
                kept.retain(|k| {
                    let itself = |g: &Override| k.removed && same_part(&k.target, &g.target);
                    let mut ups = gone.iter().filter(|g| is_under(&k.target, &g.target));
                    ups.all(itself)
                });
            }
        }
        let why = |o: &Override| {
            format!(
                "`{}` can not be changed in `{logical}`, a variant, {NO_NAME}: rename it in the \
                 prefab it comes from",
                o.target
            )
        };
        let given = Given {
            prefab: logical.to_string(),
            content,
            stale,
            unfit,
            kept: kept.iter().map(why).collect(),
            breaks: Vec::new(),
        };
        Ok((given, kept))
    }

    /// Put what [`given`](Self::given) made in the library, and `left` in the
    /// place of the instance at `path`. When one of `changes`, what was given,
    /// names what no other instance has it is an error, and everything is as it
    /// was.
    fn keep(
        &mut self,
        scene: &mut Scene,
        path: &[usize],
        left: PrefabInstance,
        mut given: Given,
        changes: &mut [Override],
    ) -> Result<Given, String> {
        let logical = given.prefab.clone();
        let targets = self.apart(scene);
        let before = self.told(&logical, scene, targets);
        let prefab = self.prefabs[&logical].clone();
        self.insert_prefab(&logical, given.content);
        let instance = put_at(scene, path, left);
        let mut now = self.told(&logical, scene, targets);
        for (now, before) in now.iter_mut().zip(before) {
            // (How many say it: another entity of the name may have before.)
            let mut had: HashMap<Told, usize> = HashMap::new();
            for m in before {
                *had.entry(m).or_default() += 1;
            }
            now.retain(|m| match had.get_mut(m) {
                Some(left @ 1..) => {
                    *left -= 1;
                    false
                }
                _ => true,
            });
        }
        let root = &self.prefabs[&logical].root.name.clone();
        // (In a part that is hidden too: the bake says nothing of it, yet.)
        let astray = self.astray(&logical);
        let refers = now[0]
            .iter()
            .filter_map(|(_, m)| Some(m.split_once("refers to `")?.1));
        let refers = refers.filter_map(|m| m.split('`').next());
        let nowhere = refers.chain(astray.iter().map(|to| &**to)).collect();
        if let Some((part, r)) = named_in(changes, root, &nowhere) {
            let part = part_name(&part, root);
            let why = format!(
                "`{part}` refers to `{r}`, which other instances of `{logical}` would not have (it \
                 is not in the prefab or hidden there, or two have the name): the change stays on \
                 the instance"
            );
            self.insert_prefab(logical, prefab);
            instance.map(|was| put_at(scene, path, was));
            return Err(why);
        }
        // (An instance in the scene, or in another prefab, that is like any of
        // its prefab has the same to say, and a variant what its base says:
        // once is enough.)
        let with: Vec<&str> = self.with_one_of(&logical).collect();
        let said = with.iter().zip(&now);
        let said: HashMap<&str, HashSet<&Told>> =
            said.map(|(p, all)| (*p, all.iter().collect())).collect();
        let mut new = Vec::new();
        for (i, all) in now.iter().enumerate().filter(|(_, all)| !all.is_empty()) {
            let of = with.get(i).copied();
            let any = of.map(any_instance);
            let all_of_it = authored(any.as_ref().unwrap_or(scene), self);
            let mut named: HashMap<&str, Vec<Option<&str>>> = HashMap::new();
            for e in &all_of_it.entities {
                let of = e.entity.prefab.as_ref().map(|i| &*i.path);
                named.entry(&e.name).or_default().push(of);
            }
            let is_known = |(on, m): &Told| {
                let mut ups = m.match_indices('/').map(|(at, _)| &m[..at]);
                ups.any(|up| {
                    let short = (*on, m.replace(&format!("{up}/"), &format!("{ANY}/")));
                    let says = |p: &str| said.get(p).is_some_and(|all| all.contains(&short));
                    let of = named.get(up).filter(|_| up != ANY);
                    of.is_some_and(|of| of.iter().all(|p| p.is_some_and(says)))
                })
            };
            let base = of.and_then(|p| self.prefabs[p].base.as_ref());
            let base = base.and_then(|b| said.get(&*b.path));
            let is_base = |m: &Told| base.is_some_and(|all| all.contains(m));
            let new_here = all.iter().filter(|m| !is_known(m) && !is_base(m));
            // (What a bake says of a variant's file is of it wherever it is.)
            let place = |m: &str| (!m.starts_with("prefab `")).then_some(i);
            new.extend(new_here.map(|(on, m)| (*on, (place(m), m.clone()))));
        }
        let all = once(new).into_iter();
        let all = all.map(|((i, m), these)| {
            let file = i.and_then(|i| with.get(i)).filter(|p| **p != logical);
            let m = m
                .replace(&format!("{ANY}/"), "")
                .replace(ANY, "an instance");
            let file = file.map(|p| format!("in `{p}`: ")).unwrap_or_default();
            format!("{file}{m}{}", on(&these, targets))
        });
        given.breaks = all.collect();
        given.content = self.prefabs[&logical].clone();
        Ok(given)
    }

    /// The prefab `logical`, and those that come from it or have one in them.
    fn with_one_of<'a>(&'a self, logical: &'a str) -> impl Iterator<Item = &'a str> {
        let others = self.prefabs.keys().map(|p| &**p);
        let others = others.filter(move |p| *p != logical && self.contains(p, logical));
        std::iter::once(logical).chain(others)
    }

    /// What a bake says on `targets`: of any instance of the prefab `logical`,
    /// of any of each other that has one in it, and, last, of `scene`.
    fn told(&self, logical: &str, scene: &Scene, targets: &[Target]) -> Vec<Vec<Told>> {
        let of = |scene: &Scene| -> Vec<Told> {
            let on = |t: &Target| (*t, resolve_for(scene, self, 0.0, *t).warnings);
            let all = targets.iter().map(on);
            all.flat_map(|(t, all)| all.into_iter().map(move |m| (t, m)))
                .collect()
        };
        let any = self.with_one_of(logical).map(|p| of(&any_instance(p)));
        any.chain([of(scene)]).collect()
    }

    /// The names that lead nowhere, or to several, in any instance of the
    /// prefab `logical`, whether it is seen or not.
    fn astray(&self, logical: &str) -> HashSet<String> {
        let scene = any_instance(logical);
        let all = authored(&scene, self);
        let mut out = HashSet::new();
        for (i, e) in all.entities.iter().enumerate() {
            let fields = e.entity.blocks().flat_map(|b| &b.fields);
            let refs = fields.flat_map(|f| f.value.refs());
            let wrong = refs.filter_map(|r| all.target(i, r).err());
            out.extend(wrong.filter_map(|why| Some(why.split('`').nth(1)?.to_string())));
        }
        out
    }

    /// Is `base` one of the bases of the prefab `logical`?
    fn comes_from(&self, logical: &str, base: &str) -> bool {
        let up = |name: &str| Some(self.prefabs.get(name)?.base.as_ref()?.path.as_str());
        let mut seen = BTreeSet::new();
        let ups = std::iter::successors(up(logical), |name| up(name));
        let mut ups = ups.take_while(|name| seen.insert(*name));
        ups.any(|name| name == base)
    }

    /// Give one change of the instance at `path` to its prefab. The others
    /// stay on the instance, and it looks the same. One that means nothing to
    /// the prefab, or names what other instances would not have, is an error
    /// with the reason, and stays where it is. One that takes away what a part
    /// of the prefab names is given, and [`Given::breaks`] says which.
    ///
    /// Of several entities added under a part, the one given comes before the
    /// others: what goes by the first of a name (the cell of a portal) may find
    /// another one.
    pub fn apply_change_to_prefab(
        &mut self,
        scene: &mut Scene,
        path: &[usize],
        change: &Change,
    ) -> Result<Given, String> {
        let mut instance = instance_at(scene, path)?.clone();
        let gone = || format!("the instance does not change this any more ({change})");
        let logical = instance.path.clone();
        let unknown = || format!("unknown prefab `{logical}`");
        let root = &self.prefabs.get(&logical).ok_or_else(unknown)?.root;
        let part = find_by_name_path_ref(root, &change.target);
        let mut taken = instance.take_all(change, part.and_then(first_kind));
        let taken = taken.as_mut().ok_or_else(gone)?;
        let change = Some(change);
        self.as_its_own(scene, path, &logical, std::slice::from_mut(taken), change)?;
        if part.is_none() {
            return Err(format!("`{}` is not in `{logical}`", taken.target));
        }
        let unfit = taken.problems(root);
        if !unfit.is_empty() {
            return Err(unfit.join("; "));
        }
        if taken.removed {
            // What it said of the part and of what was under it goes too.
            let gone = |o: &Override| is_under(&o.target, &taken.target);
            instance.overrides.retain(|o| !gone(o));
        }
        // What it said of parts that were not there is not said of the ones
        // the prefab has from now on.
        let new = taken.added.iter();
        let new = new.map(|a| child_path(&target_path(&taken.target), &a.name));
        let mut new: Vec<String> = new.collect();
        new.retain(|part| find_by_name_path_ref(root, part).is_none());
        let of_new = |o: &mut Override| new.iter().any(|part| is_under(&o.target, part));
        let stale = instance.overrides.extract_if(.., of_new);
        let stale: Vec<String> = stale.map(|o| o.target).collect();
        let (mut given, _) = self.given(&logical, vec![taken.clone()])?;
        if let Some(why) = given.kept.pop() {
            return Err(why);
        }
        given.stale = stale;
        let taken = std::slice::from_mut(taken);
        self.keep(scene, path, instance, given, taken)
    }

    /// Push the per-instance overrides of the instance at `path` into its
    /// prefab (Unity's *Apply overrides*): the prefab changes for every
    /// instance, this instance's overrides are cleared. Stale overrides
    /// (targets renamed away) are dropped and reported. A change that a variant
    /// has no way to say stays on the instance, which looks the same, and is
    /// reported too ([`Given::kept`]). With nothing else to give, or when what
    /// is given names what no other instance would have, it is an error, and
    /// nothing changes.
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
        self.as_its_own(scene, path, &logical, &mut all, None)?;
        let (given, kept) = self.given(&logical, all.clone())?;
        if let Some(why) = given
            .kept
            .first()
            .filter(|_| given.content == self.prefabs[&logical])
        {
            return Err(why.clone());
        }
        let left = PrefabInstance {
            path: logical,
            overrides: kept,
        };
        self.keep(scene, path, left, given, &mut all)
    }

    /// The references in `changes` of the instance at `path`, as its prefab
    /// writes them. One to something outside the instance is an error: in the
    /// prefab it would point every instance at that one entity. So is one to an
    /// entity that the instance adds and keeps, when `alone` is all that goes:
    /// the others would have nothing there.
    fn as_its_own(
        &self,
        scene: &Scene,
        path: &[usize],
        prefab: &str,
        changes: &mut [Override],
        alone: Option<&Change>,
    ) -> Result<(), String> {
        let unknown = || format!("unknown prefab `{prefab}`");
        let prefab = self.prefabs.get(prefab).ok_or_else(unknown)?;
        let name = scene.draw_name(path).ok_or("no entity at that path")?;
        let root = format!("{name}/{}", prefab.root.name);
        let all = Said::new(instance_at(scene, path)?.overrides.clone());
        let goes = |at: usize, nth: usize| {
            let added = |c: &Change| matches!(c.what, Changed::Added { nth: n, .. } if n == nth);
            alone.is_none_or(|c| c.at == at && added(c))
        };
        let mut outside = None;
        for o in changes {
            let target = o.target.clone();
            each_ref_of(o, false, &mut |r, nested| {
                if nested && is_relative(r) {
                    return; // (That one's own.)
                }
                let own = match is_relative(r) {
                    true => Some(r.clone()),
                    false => relative(r, &root).filter(|_| !nested),
                };
                let whose_is = match own {
                    None => "this scene's",
                    Some(short) => {
                        let below = short.strip_prefix("./").unwrap_or_default();
                        match all.whose(&prefab.root, below) {
                            Some(Whose::Added { at, nth, .. }) if !goes(at, nth) => {
                                "only in this instance"
                            }
                            _ => return *r = short,
                        }
                    }
                };
                outside.get_or_insert((target.clone(), r.clone(), whose_is));
            });
        }
        match outside {
            None => Ok(()),
            Some((target, r, whose_is)) => Err(format!(
                "`{}` refers to `{r}`, which is {whose_is}: the prefab can not name it, so \
                 the change stays on the instance",
                part_name(&target, &prefab.root.name)
            )),
        }
    }

    /// Turn the instance at `path`, with what it changes, into a variant
    /// `logical` of its prefab (returned, for the caller to save, without what
    /// changes nothing there), and into an instance of that. One that is there
    /// already is an error: its instances would become another thing.
    pub fn make_variant(
        &mut self,
        scene: &mut Scene,
        path: &[usize],
        logical: &str,
    ) -> Result<Given, String> {
        let mut base = instance_at(scene, path)?.clone();
        let old = base.path.clone();
        if let Some(why) = self.broken(&old) {
            return Err(format!("prefab `{old}`: {why}"));
        }
        if self.contains(&old, logical) {
            return Err(format!("`{logical}` can not be a variant of itself"));
        }
        if self.prefabs.contains_key(logical) {
            return Err(format!("there is a prefab `{logical}` already"));
        }
        self.no_circle(logical, &base.overrides)?;
        self.as_its_own(scene, path, &old, &mut base.overrides, None)?;
        let unknown = || format!("unknown prefab `{old}`");
        let root = &self.prefabs.get(&old).ok_or_else(unknown)?.root;
        let stale;
        let unfit;
        (base.overrides, stale, unfit) = fitting(base.overrides, root);
        self.insert_prefab(logical, Prefab::variant(base));
        if let Some(i) = scene.get_mut(path).and_then(|e| e.prefab.as_mut()) {
            *i = PrefabInstance::new(logical);
        }
        Ok(Given {
            prefab: logical.to_string(),
            content: self.prefabs[logical].clone(),
            stale,
            unfit,
            kept: Vec::new(),
            breaks: Vec::new(),
        })
    }

    /// Does an instance of the prefab `logical` have one of `other` in it
    /// (`other` itself included)? Such a one inside `other` is a cycle.
    pub fn contains(&self, logical: &str, other: &str) -> bool {
        self.reaches(logical, other, &mut Vec::new())
    }

    /// Is there an instance in `e`, or under it, that has one of `other` in it?
    fn uses(&self, e: &Entity, other: &str, seen: &mut Vec<String>) -> bool {
        e.prefab.iter().any(|i| {
            let mut added = i.overrides.iter().flat_map(|o| &o.added);
            self.reaches(&i.path, other, seen) || added.any(|a| self.uses(a, other, seen))
        }) || e.children.iter().any(|c| self.uses(c, other, seen))
    }

    fn reaches(&self, logical: &str, other: &str, seen: &mut Vec<String>) -> bool {
        if logical == other {
            return true;
        }
        if seen.iter().any(|s| s == logical) {
            return false;
        }
        seen.push(logical.to_string());
        let Some(p) = self.prefabs.get(logical) else {
            return false;
        };
        let base = p.base.as_ref();
        base.is_some_and(|b| self.reaches(&b.path, other, seen)) || self.uses(&p.root, other, seen)
    }

    /// An error when `changes` put the prefab `logical` inside itself.
    fn no_circle(&self, logical: &str, changes: &[Override]) -> Result<(), String> {
        let mut added = changes.iter().flat_map(|o| &o.added);
        match added.find(|a| self.uses(a, logical, &mut Vec::new())) {
            None => Ok(()),
            Some(a) => Err(format!(
                "`{}` has an instance of `{logical}` in it, and a prefab can not be inside itself",
                a.name
            )),
        }
    }
}

/// The part `target`, to tell somebody of it.
fn part_name<'a>(target: &'a str, root: &'a str) -> &'a str {
    match target {
        "" => root,
        part => part,
    }
}

/// A scene with an instance of `logical` that says nothing.
fn any_instance(logical: &str) -> Scene {
    let mut any = Scene::new("any");
    any.entities.push(Entity {
        prefab: Some(PrefabInstance::new(logical)),
        ..Entity::new(ANY)
    });
    any
}

/// The first name in `changes`, of a prefab whose root is `root`, that is one
/// of `nowhere`, as any instance of it has them: the part it is said of, and it.
fn named_in(
    changes: &mut [Override],
    root: &str,
    nowhere: &HashSet<&str>,
) -> Option<(String, String)> {
    let mut found = None;
    if nowhere.is_empty() {
        return found;
    }
    let root = format!("{ANY}/{root}");
    for o in changes {
        let target = o.target.clone();
        each_ref_of(o, false, &mut |r, nested| {
            if !nested && found.is_none() && nowhere.contains(&*absolute(r, &root)) {
                found = Some((target.clone(), r.clone()));
            }
        });
    }
    found
}

/// `instance` in the place of the one at `path`.
fn put_at(scene: &mut Scene, path: &[usize], instance: PrefabInstance) -> Option<PrefabInstance> {
    let there = scene.get_mut(path)?.prefab.as_mut()?;
    Some(std::mem::replace(there, instance))
}

pub(crate) fn instance_at<'a>(
    scene: &'a Scene,
    path: &[usize],
) -> Result<&'a PrefabInstance, String> {
    let entity = scene.get(path).ok_or("no entity at that path")?;
    let instance = entity.prefab.as_ref();
    instance.ok_or_else(|| "entity is not a prefab instance".into())
}

/// Did somebody ask for the same bits? (`NaN` included: a difference that can
/// not be told is none.)
fn same3(a: [f32; 3], b: [f32; 3]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

/// What an instance changes in the part `theirs` (at `target` in its prefab)
/// to have `mine` there, what is under it aside, and what no override says.
pub(crate) fn own_differences(
    mine: &Entity,
    theirs: &Entity,
    target: &str,
) -> (Override, Vec<String>) {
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
        fixed,
        merge,
        proxy,
        decal,
        paint,
        auto_masks,
        kit,
        run,
        loosen,
        foliage,
        ground,
        anim_graph,
        props: _,
        blocks: _,
        platforms,
        children: _,
        part: _,
    } = mine;
    let mut o = Override {
        target: target.to_string(),
        ..Override::default()
    };
    let mut lost = Vec::new();
    let whole = [
        ("tags", *tags == theirs.tags),
        ("sprite", same(sprite, &theirs.sprite)),
        ("prefab", same(prefab, &theirs.prefab)),
        ("sound", same(sound, &theirs.sound)),
        ("cell or portal", same(vis, &theirs.vis)),
        ("glow", same(glow, &theirs.glow)),
        ("particles", same(particles, &theirs.particles)),
        ("camera", same(camera, &theirs.camera)),
        ("character", same(character, &theirs.character)),
        ("outline", same(outline, &theirs.outline)),
        ("animation graph", same(anim_graph, &theirs.anim_graph)),
        ("platforms", same(platforms, &theirs.platforms)),
        ("proxy", same(proxy, &theirs.proxy)),
        ("auto masks", same(auto_masks, &theirs.auto_masks)),
        ("kit", same(kit, &theirs.kit)),
        ("run", same(run, &theirs.run)),
        ("loosen", same(loosen, &theirs.loosen)),
        ("foliage", same(foliage, &theirs.foliage)),
        ("ground", same(ground, &theirs.ground)),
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
    if !same3(transform.rot, was.rot) || !same(&transform.quat, &was.quat) {
        t.set_rotation(transform);
    }
    o.visible = (*visible != theirs.visible).then_some(*visible);
    if !same(model, &theirs.model) {
        match (model, &theirs.model) {
            // The material and the tint alone, where that is all there is.
            (Some(m), Some(was)) if like(m, was) => {
                o.material = m.material.clone().filter(|_| m.material != was.material);
                o.tint = m.tint.filter(|_| m.tint != was.tint);
                if m.palette_tint != was.palette_tint {
                    o.palette_tint.clone_from(&m.palette_tint);
                }
            }
            _ => o.model = Some(swap(model)),
        }
    }
    if !same(collider, &theirs.collider) {
        o.collider = Some(swap(collider));
    }
    if !same(light, &theirs.light) {
        o.light = Some(swap(light));
    }
    if !same(shadow, &theirs.shadow) {
        o.shadow = *shadow;
        lost.extend(shadow.is_none().then(|| "shadow".to_string()));
    }
    // An override gives these and can not take them away.
    if *fixed != theirs.fixed {
        o.fixed = *fixed;
        lost.extend(fixed.is_none().then(|| "static".to_string()));
    }
    if *merge != theirs.merge {
        o.merge = *merge;
        lost.extend(merge.is_none().then(|| "merge".to_string()));
    }
    if *paint != theirs.paint {
        o.paint = paint.clone();
        lost.extend(paint.is_none().then(|| "paint".to_string()));
    }
    if !same(decal, &theirs.decal) {
        o.decal = Some(swap(decal));
    }
    if !block_differences(mine, theirs, &mut o) {
        lost.push("props".into());
    }
    (o, lost)
}

/// Is `mine` the model `theirs` but for a material, a tint and palette tints,
/// which an override can give and not take away?
pub(crate) fn like(mine: &ModelComponent, theirs: &ModelComponent) -> bool {
    let but = ModelComponent {
        material: mine.material.clone(),
        tint: mine.tint,
        palette_tint: mine.palette_tint.clone(),
        ..theirs.clone()
    };
    same(&but, mine)
        && (mine.material.is_some() || theirs.material.is_none())
        && (mine.tint.is_some() || theirs.tint.is_none())
        && (!mine.palette_tint.is_empty() || theirs.palette_tint.is_empty())
}

/// The same entity, with the same under it, by another name?
pub(crate) fn same_but_name(a: &Entity, b: &Entity) -> bool {
    // (The first line is all that most of them need.)
    a.transform == b.transform
        && a.children.len() == b.children.len()
        && {
            let (diff, lost) = own_differences(a, b, "");
            diff.is_empty() && lost.is_empty()
        }
        && a.children == b.children
}

/// The name path of the child `name` of the part `target`.
pub(crate) fn child_path(target: &str, name: &str) -> String {
    match target {
        "" => name.to_string(),
        _ => format!("{target}/{name}"),
    }
}

/// Name -> the first of `list` that has it: the one an override finds.
pub(crate) fn first_places(list: &[Entity]) -> HashMap<&str, usize> {
    let all = list.iter().enumerate().rev();
    all.map(|(i, e)| (e.name.as_str(), i)).collect()
}

/// Can an override name the `i`th of `list`, whose first of each name are
/// `firsts`?
pub(crate) fn nameable(list: &[Entity], firsts: &HashMap<&str, usize>, i: usize) -> bool {
    let name = list[i].name.as_str();
    !name.is_empty() && !name.contains('/') && firsts.get(name) == Some(&i)
}

/// Why one can not.
pub(crate) const NO_NAME: &str =
    "where no override can name it (another part has its name, or it has none)";

/// Which of `mine` each of `was` is, by name. Of several with one name, first
/// the ones that did not change.
pub(crate) fn pairs(was: &[Entity], mine: &[Entity]) -> Vec<Option<usize>> {
    // Name -> how many there were, and the ones there are.
    let mut all: HashMap<&str, (usize, Vec<usize>)> = HashMap::new();
    for e in was {
        all.entry(e.name.as_str()).or_default().0 += 1;
    }
    for (i, e) in mine.iter().enumerate() {
        if let Some((_, now)) = all.get_mut(e.name.as_str()) {
            now.push(i);
        }
    }
    let mut out = vec![None; was.len()];
    let mut rest = Vec::new();
    for (at, e) in was.iter().enumerate() {
        let (before, now) = all.get_mut(e.name.as_str()).expect("counted");
        let same = match now[..] {
            [_] if *before == 1 => Some(0),
            _ => now.iter().position(|i| mine[*i] == *e),
        };
        match same {
            Some(i) => out[at] = Some(now.remove(i)),
            None => rest.push(at),
        }
    }
    for at in rest {
        let (_, now) = all.get_mut(was[at].name.as_str()).expect("counted");
        out[at] = (!now.is_empty()).then(|| now.remove(0));
    }
    out
}

/// The kind of a part's first block, which `props` in an override is about.
pub(crate) fn first_kind(part: &Entity) -> Option<&str> {
    part.blocks().next().map(|b| b.kind.as_str())
}

pub(crate) fn swap<T: Clone>(new: &Option<T>) -> Swap<T> {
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
        let fields = fields.filter(|(x, y)| !same(&x.value, &y.value));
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
