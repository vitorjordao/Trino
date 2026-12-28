//! Several entities edited as one (issue #330, ADR 0109).
//!
//! The Inspector shows the active entity and edits it as it always did. When
//! others are selected with it, [`spread`] compares the entity with what it
//! was before the panels had it and gives the others what changed: a field,
//! not the component it is in. So there is one Inspector, every edit of it is
//! an edit of all the entities selected, and a field nobody touched keeps the
//! value each of them has.
//!
//! | File | What |
//! |---|---|
//! | [`fields`] | the fields of every component: where two differ, writing one |
//! | [`blocks`] | the blocks of props: their fields, and what is done to a block |
//! | [`clip`] | the values of a component as text, for the clipboard |
//!
//! Nothing here draws: `panels/marks.rs` shows what [`Mixed`] and [`changed`]
//! find.

pub mod blocks;
pub mod clip;
pub mod fields;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use trino_scene::schema::PropsSchema;
use trino_scene::{
    AnimComponent, AnimGraphComponent, ColliderComponent, Entity, LampShadowDef, LightComponent,
    LightKindDef, ModelComponent, OutlineComponent, Scene, ShapeDef, SoundComponent,
    SpriteComponent, Transform, VisComponent,
};

use crate::doc::Doc;
pub use fields::{At, Fields};

/// An entity without what is under it. The children stay where they are: a
/// group of thousands is not copied to edit its name.
pub fn alone(scene: &mut Scene, path: &[usize]) -> Option<Entity> {
    let e = scene.get_mut(path)?;
    let children = std::mem::take(&mut e.children);
    let copy = e.clone();
    e.children = children;
    Some(copy)
}

/// Give `to` what an edit changed of an entity, from `was` to `now`
/// ([`Fields::write`]). Not its name, which is how others find it, nor what is
/// under it.
pub fn write(was: &Entity, now: &Entity, to: &mut Entity, said: &[At]) {
    // (All of them: a component added to the format is added here.)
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
        character,
        outline,
        anim_graph,
        props: _,
        blocks: _,
        platforms,
        children: _,
    } = now;
    let at = |name: &str| At::ENTITY.field(name);
    macro_rules! each {
        ($($name:ident)*) => {
            $(Fields::write(&was.$name, $name, &mut to.$name, at(stringify!($name)), said);)*
        };
    }
    fields::write_set(&was.tags, tags, &mut to.tags, at("tags"), said);
    each! { transform visible sprite model prefab collider sound vis shadow glow light character platforms }
    // An outline is around a model, and a graph moves the one it is made for.
    let with = |to: &Entity| to.model.is_some();
    if was.outline.is_some() || outline.is_none() || with(to) {
        Fields::write(&was.outline, outline, &mut to.outline, at("outline"), said);
    }
    let path = |e: &Entity| e.model.as_ref().map(|m| m.path.clone());
    if was.anim_graph.is_some() || anim_graph.is_none() || path(now) == path(to) {
        Fields::write(
            &was.anim_graph,
            anim_graph,
            &mut to.anim_graph,
            at("anim_graph"),
            said,
        );
    }
    blocks::write(was, now, to, said);
}

/// Every field where two entities differ.
pub fn differ(a: &Entity, b: &Entity, out: &mut dyn FnMut(At)) {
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
        character,
        outline,
        anim_graph,
        props: _,
        blocks: _,
        platforms,
        children: _,
    } = a;
    let at = |name: &str| At::ENTITY.field(name);
    macro_rules! each {
        ($($name:ident)*) => {
            $(Fields::differ($name, &b.$name, at(stringify!($name)), out);)*
        };
    }
    fields::differ_set(tags, &b.tags, at("tags"), out);
    each! {
        transform visible sprite model prefab collider sound vis shadow glow light character
        outline anim_graph platforms
    }
    blocks::differ(a, b, out);
}

/// Where the entities selected with the active one differ from it.
#[derive(Clone, Debug, Default)]
pub struct Mixed {
    at: HashMap<At, usize>,
    /// How many are selected beside the active one.
    pub others: usize,
    /// The blocks the active one lacks, and how many have each.
    pub blocks: BTreeMap<String, usize>,
}

impl Mixed {
    pub fn of<'a>(active: &Entity, others: impl IntoIterator<Item = &'a Entity>) -> Mixed {
        let mut mixed = Mixed::default();
        for e in others {
            mixed.others += 1;
            differ(active, e, &mut |at| *mixed.at.entry(at).or_default() += 1);
            for (which, _) in blocks::each(e) {
                if which.place(active).is_none() {
                    *mixed.blocks.entry(which.label()).or_default() += 1;
                }
            }
        }
        mixed
    }

    /// How many of the others have something else here.
    pub fn count(&self, at: At) -> usize {
        self.at.get(&at).copied().unwrap_or(0)
    }
}

/// What the Inspector works out of the whole selection, or of the whole
/// scene, kept until one of them changes: with ten thousand entities selected
/// an idle frame looks at none.
#[derive(Default)]
pub struct Watch {
    mixed: (Option<u64>, Rc<Mixed>),
    cells: (Option<u64>, Rc<Vec<String>>),
}

impl Watch {
    /// Where the others selected differ from `active`, the one shown.
    pub fn mixed(&mut self, doc: &Doc, active: &Entity) -> Rc<Mixed> {
        if doc.extra.is_empty() {
            return Rc::default();
        }
        let mut key = DefaultHasher::new();
        (&doc.path, doc.edits, &doc.selected, &doc.extra).hash(&mut key);
        let key = Some(key.finish());
        if self.mixed.0 != key {
            let others = doc
                .extra
                .iter()
                .filter(|p| doc.selected.as_ref() != Some(*p));
            let others = others.filter_map(|p| doc.scene.get(p));
            self.mixed = (key, Rc::new(Mixed::of(active, others)));
        }
        self.mixed.1.clone()
    }

    /// The selection was edited, and the undo step is not there yet.
    pub fn edited(&mut self) {
        self.mixed.0 = None;
    }

    /// The names of the rooms of the scene.
    pub fn cells(&mut self, doc: &Doc) -> Rc<Vec<String>> {
        let mut key = DefaultHasher::new();
        (&doc.path, doc.edits).hash(&mut key);
        let key = Some(key.finish());
        if self.cells.0 != key {
            let mut names = Vec::new();
            doc.scene.walk(|_, e| {
                if matches!(e.vis, Some(VisComponent::Cell { .. })) {
                    names.push(e.name.clone());
                }
            });
            self.cells = (key, Rc::new(names));
        }
        self.cells.1.clone()
    }
}

/// The components `e` may have, by their key in the file, and whether it has
/// each. (A transform, tags and `visible` are of every entity.)
pub fn components(e: &Entity) -> [(&'static str, bool); 12] {
    macro_rules! has {
        ($($key:ident)*) => { [$((stringify!($key), e.$key.is_some())),*] };
    }
    has! { model sprite prefab collider character shadow anim_graph outline glow light sound vis }
}

/// What the Inspector did with the active entity in a frame.
pub struct Edit {
    /// The entity before the panels had it.
    pub was: Entity,
    /// See [`write`].
    pub said: Vec<At>,
    /// The fields to put back to their default.
    pub reset: Vec<At>,
    /// Done to every entity selected, with its own values.
    pub each: Vec<fn(&mut Entity)>,
    pub block: Option<blocks::BlockEdit>,
    /// A number is being dragged.
    pub dragged: bool,
}

/// What came of an [`Edit`].
#[derive(Debug, Default, PartialEq)]
pub struct Done {
    pub edited: bool,
    /// What the person may not expect.
    pub says: Option<String>,
}

impl Edit {
    /// Put it in the document, for every entity selected. The undo step is
    /// the document's: one, as the edit is one.
    pub fn apply(mut self, doc: &mut Doc, schema: Option<&PropsSchema>) -> Done {
        let Some(path) = doc.selected.clone() else {
            return Done::default();
        };
        if !self.reset.is_empty() {
            if let Some(e) = doc.scene.get_mut(&path) {
                reset(e, schema, &self.reset);
            }
            self.said.append(&mut self.reset);
        }
        let mut done = Done {
            edited: spread(doc, &self.was, &self.said, self.dragged),
            says: None,
        };
        let paths = doc.selection();
        for what in &self.each {
            for p in &paths {
                doc.scene.get_mut(p).into_iter().for_each(what);
            }
            done.edited = true;
        }
        if let Some(edit) = self.block {
            let left = edit.apply_all(&mut doc.scene, &paths, schema);
            done.edited = true;
            done.says = (left > 0).then(|| {
                format!(
                    "{left} of the {} selected stayed as they were: {}",
                    paths.len(),
                    edit.why()
                )
            });
        }
        done
    }
}

/// Give what changed of the active entity since `was` to the others selected,
/// as part of the same undo step. `said` are fields somebody wrote whatever
/// they had. While a number is dragged (`dragged`), one of the transform moves
/// each entity's own by as much ([`along`]). Was there anything to give?
pub fn spread(doc: &mut Doc, was: &Entity, said: &[At], dragged: bool) -> bool {
    let Some(path) = doc.selected.clone() else {
        return false;
    };
    let Some(now) = alone(&mut doc.scene, &path) else {
        return false;
    };
    if doc.extra.is_empty() || said.is_empty() && now == *was {
        return false;
    }
    let from = doc.before_edit(&path).map(|e| e.transform);
    let others = std::mem::take(&mut doc.extra);
    for p in others.iter().filter(|p| **p != path) {
        let base = doc.before_edit(p).map(|e| e.transform);
        let Some(to) = doc.scene.get_mut(p) else {
            continue;
        };
        let had = to.transform;
        write(was, &now, to, said);
        let t = &mut to.transform;
        if let (true, Some(from), Some(base)) = (dragged && said.is_empty(), from, base) {
            along([&was.transform, &now.transform, &from], [&had, &base], t);
        }
        // Back where the edit began, it is the rotation it was, to the bit.
        if let Some(base) = base
            && t.rot.map(f32::to_bits) == base.rot.map(f32::to_bits)
            && t.rot != had.rot
        {
            t.quat = base.quat;
        }
    }
    doc.extra = others;
    true
}

/// A drag of the active entity's numbers, for another one: its position and
/// its angles go as far, its scale grows as many times, all from where they
/// were when the drag began, so nothing is rounded twice.
///
/// `was` and `now` are this frame's, `from` the active entity's when the drag
/// began, `had` and `base` the other's before this frame and then.
fn along([was, now, from]: [&Transform; 3], [had, base]: [&Transform; 2], to: &mut Transform) {
    let mut angles = had.rot;
    for i in 0..3 {
        if was.pos[i] != now.pos[i] {
            to.pos[i] = plus(base.pos[i], now.pos[i], from.pos[i]);
        }
        if was.rot[i] != now.rot[i] {
            angles[i] = plus(base.rot[i], now.rot[i], from.rot[i]);
        }
        if was.scale[i] != now.scale[i] {
            to.scale[i] = times(base.scale[i], now.scale[i], from.scale[i]);
        }
    }
    (to.rot, to.quat) = (had.rot, had.quat);
    to.set_rot(angles);
}

/// The number a person reads: 0.1 and not the nearest `f32` to it.
fn read(v: f32) -> f64 {
    v.to_string().parse().unwrap_or(f64::from(v))
}

/// `base` moved by as much as `from` was to be `now`.
fn plus(base: f32, now: f32, from: f32) -> f32 {
    if now == from {
        return base;
    }
    (read(base) + read(now) - read(from)) as f32
}

/// `base` as many times larger as `now` is than `from`, in six digits.
fn times(base: f32, now: f32, from: f32) -> f32 {
    if now == from {
        return base;
    }
    if from == 0.0 || now == 0.0 {
        return plus(base, now, from);
    }
    let v = read(base) * read(now) / read(from);
    format!("{v:.5e}").parse().unwrap_or(v as f32)
}

/// What the components of `e` would be, new: the first as somebody adds them,
/// the second with the choices `e` has made (a box, a cone, a shadow) and the
/// numbers those start with. What names something (a mesh, a sound) has no
/// default: it is the same in both.
fn defaults(e: &Entity) -> [Entity; 2] {
    let mut new = Entity::new(e.name.clone());
    new.transform.quat = e.transform.quat.map(|_| [0.0, 0.0, 0.0, 1.0]);
    new.visible = e.visible;
    new.tags.clone_from(&e.tags);
    new.prefab.clone_from(&e.prefab);
    new.platforms.clone_from(&e.platforms);
    new.set_blocks(e.blocks().cloned().collect());
    new.sprite = e.sprite.as_ref().map(|s| SpriteComponent::new(&s.path));
    new.model = e.model.as_ref().map(|m| ModelComponent::new(&m.path));
    new.sound = e.sound.as_ref().map(|s| SoundComponent::new(&s.path));
    new.collider = e.collider.as_ref().map(|_| ColliderComponent::default());
    new.shadow = e.shadow.map(|_| Default::default());
    new.glow = e.glow.as_ref().map(|_| Default::default());
    new.light = e.light.as_ref().map(|_| LightComponent::default());
    new.character = e.character.as_ref().map(|_| Default::default());
    new.outline = e.outline.as_ref().map(|_| OutlineComponent::default());
    new.anim_graph = e.anim_graph.as_ref().map(|g| AnimGraphComponent {
        graph: g.graph.clone(),
        state: None,
        params: Default::default(),
        root_motion: true,
    });
    new.vis = e.vis.as_ref().map(|v| match v {
        VisComponent::Cell { .. } => cell(),
        VisComponent::Portal { a, b, .. } => portal(a.clone(), b.clone()),
    });
    let mut like = new.clone();
    if let (Some(m), Some(l)) = (&e.model, &mut like.model) {
        l.anim = m.anim.as_ref().map(|a| AnimComponent {
            clip: a.clip.clone(),
            speed: 1.0,
        });
    }
    if let (Some(c), Some(l)) = (&e.collider, &mut like.collider) {
        l.shape = shape_like(&c.shape);
    }
    if let (Some(c), Some(l)) = (&e.light, &mut like.light) {
        if matches!(c.kind, LightKindDef::Spot { .. }) {
            l.kind = LightKindDef::SPOT;
        }
        l.shadow = c.shadow.map(|_| LampShadowDef::default());
    }
    [new, like]
}

/// A new collider of the shape `s` is.
pub fn shape_like(s: &ShapeDef) -> ShapeDef {
    match s {
        ShapeDef::Auto => ShapeDef::Auto,
        ShapeDef::Box { .. } => ShapeDef::Box { size: [1.0; 3] },
        ShapeDef::Sphere { .. } => ShapeDef::Sphere { radius: 0.5 },
        ShapeDef::Capsule { .. } => ShapeDef::Capsule {
            radius: 0.4,
            height: 1.8,
        },
        ShapeDef::Ramp { .. } => ShapeDef::Ramp {
            size: [2.0, 1.0, 2.0],
            dir: trino_scene::RampDirDef::PosX,
        },
        ShapeDef::Mesh(m) => ShapeDef::Mesh(m.clone()),
    }
}

/// A new room.
pub fn cell() -> VisComponent {
    VisComponent::Cell {
        size: [8.0, 4.0, 8.0],
        groups: Vec::new(),
    }
}

/// A new doorway between two rooms.
pub fn portal(a: String, b: String) -> VisComponent {
    VisComponent::Portal {
        size: [1.5, 2.5, 0.2],
        a,
        b,
    }
}

/// The fields of `e` that are not what a new one has: what can be reset. A
/// field of props has the default its schema says; without a schema it has
/// none.
pub fn changed(e: &Entity, schema: Option<&PropsSchema>) -> HashSet<At> {
    let mut all = HashSet::new();
    for new in defaults(e) {
        differ(e, &new, &mut |at| {
            all.insert(at);
        });
    }
    if let Some(schema) = schema {
        blocks::changed(e, schema, &mut |at| {
            all.insert(at);
        });
    }
    all
}

/// Put the fields `said` of `e` back to what a new one has.
pub fn reset(e: &mut Entity, schema: Option<&PropsSchema>, said: &[At]) {
    for new in defaults(e).iter().rev() {
        write(new, new, e, said);
    }
    if let Some(schema) = schema {
        blocks::reset(e, schema, said);
    }
}
