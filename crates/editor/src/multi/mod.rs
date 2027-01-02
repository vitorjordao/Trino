//! Several entities edited as one (issue #330, ADR 0109).
//!
//! The Inspector shows the active entity and edits it as it always did. When
//! others are selected with it, [`Edit::apply`] compares the entity with what
//! it was before the panels had it and gives the others what changed and
//! nothing beside it: an axis of a position, not the position, and not the
//! component it is in. So there is one Inspector, every edit of it is an edit
//! of all the entities selected, and what nobody touched is as each has it.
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
use std::rc::Rc;

use trino_scene::art::{FoliageArea, FoliageDef};
use trino_scene::prefab::{BlockOverride, TransformOverride};
use trino_scene::schema::PropsSchema;
use trino_scene::{
    AnimComponent, AnimGraphComponent, ColliderComponent, Entity, LampShadowDef, LightComponent,
    LightKindDef, ModelComponent, OutlineComponent, ParticlesComponent, PrefabInstance, ShapeDef,
    SoundComponent, SpriteComponent, Transform, VisComponent,
};

use crate::changes::Tracked;
use crate::doc::Doc;
pub use fields::{At, Fields};

/// An entity without what is under it. The children stay where they are: a
/// group of thousands is not copied to edit its name.
pub fn alone(scene: &mut Tracked, path: &[usize]) -> Option<Entity> {
    let own = scene.own(path)?;
    Some(Entity::clone(&own))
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
    } = now;
    let at = |name: &str| At::ENTITY.field(name);
    macro_rules! each {
        ($($name:ident)*) => {
            $(Fields::write(&was.$name, $name, &mut to.$name, at(stringify!($name)), said);)*
        };
    }
    fields::write_set(&was.tags, tags, &mut to.tags, at("tags"), said);
    each! { transform visible sprite model prefab collider sound vis shadow glow light particles camera character platforms }
    // (`static` is the entity's `fixed`.)
    Fields::write(&was.fixed, fixed, &mut to.fixed, at("static"), said);
    each! { merge proxy decal auto_masks kit run loosen foliage ground }
    // Paint is over one model's vertices: only those that draw it take it.
    if to.model.as_ref().map(|m| &m.path) == now.model.as_ref().map(|m| &m.path) {
        Fields::write(&was.paint, paint, &mut to.paint, at("paint"), said);
    }
    // An outline is around a model, and a graph moves the one it is made for:
    // no other gets one, and one that has a graph of its own keeps it.
    if to.outline.is_some() || to.model.is_some() {
        Fields::write(&was.outline, outline, &mut to.outline, at("outline"), said);
    }
    let path = |e: &Entity| e.model.as_ref().map(|m| m.path.clone());
    let at = at("anim_graph");
    if path(now) == path(to) || was.anim_graph.is_some() && anim_graph.is_none() {
        Fields::write(&was.anim_graph, anim_graph, &mut to.anim_graph, at, said);
    } else if let (Some(w), Some(n), Some(to)) = (&was.anim_graph, anim_graph, &mut to.anim_graph) {
        let at = at.field("root_motion");
        Fields::write(
            &w.root_motion,
            &n.root_motion,
            &mut to.root_motion,
            at,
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
    } = a;
    let at = |name: &str| At::ENTITY.field(name);
    macro_rules! each {
        ($($name:ident)*) => {
            $(Fields::differ($name, &b.$name, at(stringify!($name)), out);)*
        };
    }
    fields::differ_set(tags, &b.tags, at("tags"), out);
    each! {
        transform visible sprite model prefab collider sound vis shadow glow light particles camera character
        outline anim_graph platforms merge proxy decal paint auto_masks kit run loosen foliage ground
    }
    Fields::differ(fixed, &b.fixed, at("static"), out);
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

/// What the Inspector works out of the whole selection, kept until the scene
/// or the selection is another: with ten thousand entities selected an idle
/// frame looks at none, nor at the list of them.
#[derive(Default)]
pub struct Watch {
    /// The scene ([`Doc::rev`]) and the selection it is of.
    of: Option<(u64, u64)>,
    mixed: Rc<Mixed>,
}

impl Watch {
    /// Where the others selected differ from `active`, the one shown.
    pub fn mixed(&mut self, doc: &mut Doc, active: &Entity) -> Rc<Mixed> {
        if doc.sel.others().is_empty() {
            return Rc::default();
        }
        // (An edit of this frame is in it too.)
        doc.sync();
        let of = Some((doc.rev(), doc.sel.rev()));
        if self.of != of {
            let others = doc.sel.others().iter();
            let others = others.filter_map(|p| doc.scene.get(p));
            (self.of, self.mixed) = (of, Rc::new(Mixed::of(active, others)));
        }
        self.mixed.clone()
    }
}

/// The components `e` may have, by their key in the file, and whether it has
/// each. (A transform, tags and `visible` are of every entity.)
pub fn components(e: &Entity) -> [(&'static str, bool); 14] {
    macro_rules! has {
        ($($key:ident)*) => { [$((stringify!($key), e.$key.is_some())),*] };
    }
    has! {
        model sprite prefab collider character shadow anim_graph outline glow light sound vis
        particles camera
    }
}

/// What the Inspector did with the active entity in a frame.
pub struct Edit {
    /// The entity before the panels had it.
    pub was: Entity,
    /// See [`write`].
    pub said: Vec<At>,
    /// The fields to put back to their default, each entity to its own: what
    /// a new light has is the same for all, the mesh of a model is not.
    pub reset: Vec<At>,
    /// Done to every entity selected, with its own values.
    pub each: Vec<Each>,
    pub block: Option<blocks::BlockEdit>,
    /// A number was dragged or stepped with the arrow keys: what was done to
    /// it is "by as much", not "this much".
    pub moved: bool,
    /// How the overrides of the prefab shown are compared.
    pub forms: Vec<Form>,
}

/// Something done to an entity, whatever values it has.
pub type Each = Box<dyn Fn(&mut Entity)>;

/// What came of an [`Edit`].
#[derive(Debug, Default, PartialEq)]
pub struct Done {
    pub edited: bool,
    /// What the person may not expect.
    pub says: Option<String>,
}

impl Edit {
    /// Nothing but what the panels changed of the entity itself.
    pub fn of(was: Entity) -> Edit {
        Edit {
            was,
            said: Vec::new(),
            reset: Vec::new(),
            each: Vec::new(),
            block: None,
            moved: false,
            forms: Vec::new(),
        }
    }

    /// Put it in the document, for every entity selected. The undo step is
    /// the document's: one, as the edit is one.
    pub fn apply(self, doc: &mut Doc, schema: Option<&PropsSchema>) -> Done {
        let mut done = Done {
            edited: self.spread(doc),
            says: None,
        };
        if done.edited && !self.said.is_empty() {
            done.says = left_out(doc, &self.said);
        }
        // (A frame nobody asked anything in copies no path.)
        if self.reset.is_empty() && self.each.is_empty() && self.block.is_none() {
            return done;
        }
        let paths = doc.selection();
        for p in &paths {
            let Some(mut e) = doc.scene.own(p) else {
                continue;
            };
            if !self.reset.is_empty() {
                reset(&mut e, schema, &self.reset);
            }
            self.each.iter().for_each(|what| what(&mut e));
        }
        done.edited = true;
        if let Some(edit) = self.block {
            let left = edit.apply_all(&mut doc.scene, &paths, schema);
            done.says = stayed(left, paths.len(), &edit.why()).or(done.says);
        }
        done
    }

    /// Give what changed of the active entity to the others selected, as part
    /// of the same undo step. Was there anything to give?
    fn spread(&self, doc: &mut Doc) -> bool {
        let was = &self.was;
        let Some(path) = doc.sel.active().cloned() else {
            return false;
        };
        if doc.sel.others().is_empty() {
            return false;
        }
        let Some(mut now) = alone(&mut doc.scene, &path) else {
            return false;
        };
        let mut changed = false;
        if now != *was {
            differ(was, &now, &mut |_| changed = true);
        }
        if !changed && self.said.is_empty() {
            return false;
        }
        let moves = self.moved && places(was) != places(&now);
        if moves {
            doc.begin_move(&path, was);
        } else {
            doc.end_move();
        }
        // (Without it, of parts, each frame's move is from where the frame began.)
        let began = doc.before_edit(&path).filter(|_| moves).map(places);
        let kept_since = began.is_some();
        let from = began.or_else(|| moves.then(|| places(was)));
        // (Its overrides as the others' are compared; the entity stays as the
        // panels left it.)
        let mut was = was.clone();
        let forms = match was.prefab == now.prefab {
            true => &[][..],
            false => &self.forms,
        };
        for e in [&mut was, &mut now] {
            forms.iter().for_each(|f| f.put(e));
        }
        let others = doc.sel.others().to_vec();
        for p in &others {
            let began = doc.before_edit(p).filter(|_| kept_since).map(places);
            let Some(mut own) = doc.scene.own(p) else {
                continue;
            };
            let to = &mut *own;
            let had = places(to);
            let kept = to.prefab.clone().filter(|_| !forms.is_empty());
            forms.iter().for_each(|f| f.put(to));
            let formed = to.prefab.clone().filter(|_| !forms.is_empty());
            write(&was, &now, to, &self.said);
            let began = began.unwrap_or_else(|| had.clone());
            if let Some(from) = &from {
                along([&places(&was), &places(&now), from], &began, to);
            }
            back(&mut to.transform, &began.own);
            back(&mut to.transform, &had.own);
            // (Who got nothing keeps the form it was written in.)
            if let (Some(kept), Some(formed), Some(to)) = (kept, formed, &mut to.prefab) {
                forms.iter().for_each(|f| f.keep(&kept, &formed, to));
            }
        }
        true
    }
}

/// Which of the others selected kept something else where `said` gave them a
/// value: it is not for them.
fn left_out(doc: &Doc, said: &[At]) -> Option<String> {
    let now = doc.scene.get(doc.sel.active()?)?;
    let others = doc.sel.others();
    let left = |p: &&Vec<usize>| {
        let mut left = false;
        if let Some(e) = doc.scene.get(p) {
            differ(now, e, &mut |at| left |= said.contains(&at));
        }
        left
    };
    let left = others.iter().filter(left).count();
    stayed(left, others.len() + 1, "it is not for the model they have")
}

fn stayed(left: usize, of: usize, why: &str) -> Option<String> {
    (left > 0).then(|| format!("{left} of the {of} selected stayed as they were: {why}"))
}

/// Where an instance writes what it changes in the fields of a part's first
/// block. A part with one block has them in the override's `props`; one with
/// several has a list for each, and may have the first's in `props` still, from
/// before it had the others. Two instances are compared in the same form.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    /// The prefab, and the part of it.
    pub prefab: String,
    pub target: String,
    /// The kind of the part's first block, and whether it has others.
    pub kind: String,
    pub several: bool,
}

impl Form {
    /// The form of every part under `root`, the prefab called `prefab`.
    pub fn of(prefab: &str, root: &Entity) -> Vec<Form> {
        fn walk(prefab: &str, e: &Entity, target: &str, out: &mut Vec<Form>) {
            let mut blocks = e.blocks();
            if let Some(first) = blocks.next() {
                out.push(Form {
                    prefab: prefab.to_string(),
                    target: target.to_string(),
                    kind: first.kind.clone(),
                    several: blocks.next().is_some(),
                });
            }
            for child in &e.children {
                let name = match target {
                    "" => child.name.clone(),
                    target => format!("{target}/{}", child.name),
                };
                walk(prefab, child, &name, out);
            }
        }
        let mut all = Vec::new();
        walk(prefab, root, "", &mut all);
        all
    }

    /// Write what `e` changes there in this form: the same values. (A block's
    /// own list is applied after `props`, so it wins.)
    fn put(&self, e: &mut Entity) {
        let Some(inst) = e.prefab.as_mut().filter(|i| i.path == self.prefab) else {
            return;
        };
        fields::edit_override(inst, &self.target, |o| {
            let first = |b: &BlockOverride| b.kind == self.kind && b.nth == 0;
            let place = o.blocks.iter().position(first);
            if self.several && !o.props.is_empty() {
                let mut fields = std::mem::take(&mut o.props);
                let i = place.unwrap_or_else(|| {
                    o.blocks.push(BlockOverride {
                        kind: self.kind.clone(),
                        ..BlockOverride::default()
                    });
                    o.blocks.len() - 1
                });
                let own = &mut o.blocks[i].fields;
                fields.retain(|f| own.iter().all(|x| x.key != f.key));
                own.splice(0..0, fields);
            } else if let (false, Some(i)) = (self.several, place) {
                let own = std::mem::take(&mut o.blocks[i].fields);
                o.props.retain(|f| own.iter().all(|x| x.key != f.key));
                o.props.extend(own);
                o.blocks.retain(|b| !b.is_empty());
            }
        });
    }

    /// Where `to` is still as [`put`](Self::put) left it, `kept` is how it was
    /// written before that.
    fn keep(&self, kept: &PrefabInstance, formed: &PrefabInstance, to: &mut PrefabInstance) {
        let of = |i: &PrefabInstance| fields::override_of(i, &self.target);
        if to.path == self.prefab && of(to) == of(formed) {
            fields::edit_override(to, &self.target, |o| *o = of(kept));
        }
    }
}

/// What a drag, or a step of the arrow keys, moves: the entity, and the parts
/// its instance puts somewhere.
#[derive(Clone, Debug, PartialEq)]
struct Places {
    own: Transform,
    parts: Vec<(String, TransformOverride)>,
}

fn places(e: &Entity) -> Places {
    let parts = e.prefab.iter().flat_map(|i| &i.overrides);
    let parts = parts.filter(|o| o.transform != TransformOverride::default());
    Places {
        own: e.transform,
        parts: parts.map(|o| (o.target.clone(), o.transform)).collect(),
    }
}

impl Places {
    fn part(&self, target: &str) -> Option<&TransformOverride> {
        let own = self.parts.iter().find(|(t, _)| t == target);
        own.map(|(_, t)| t)
    }
}

/// A move of the active entity's numbers, for another one: positions and
/// angles go as far, scales grow as many times, all from where they were when
/// the move began, so nothing is rounded twice.
///
/// `was` and `now` are this frame's; `from` is where the active entity began,
/// `base` where this one did.
fn along([was, now, from]: [&Places; 3], base: &Places, to: &mut Entity) {
    let mut rot = to.transform.rot;
    let [w, n, f] = [&was.own, &now.own, &from.own];
    follow(
        [&w.pos, &n.pos, &f.pos],
        &base.own.pos,
        plus,
        &mut to.transform.pos,
    );
    follow([&w.rot, &n.rot, &f.rot], &base.own.rot, plus, &mut rot);
    follow(
        [&w.scale, &n.scale, &f.scale],
        &base.own.scale,
        times,
        &mut to.transform.scale,
    );
    to.transform.set_rot(rot);
    let Some(inst) = &mut to.prefab else {
        return;
    };
    for (target, n) in &now.parts {
        let (Some(w), Some(f), Some(b)) = (was.part(target), from.part(target), base.part(target))
        else {
            continue;
        };
        if w == n {
            continue;
        }
        fields::edit_override(inst, target, |o| {
            let t = &mut o.transform;
            let mut each = |of: fn(&mut TransformOverride) -> &mut Option<[f32; 3]>, by| {
                let [mut w, mut n, mut f, mut b] = [*w, *n, *f, *b];
                let all = [&mut w, &mut n, &mut f, &mut b].map(|t| *of(t));
                if let ([Some(w), Some(n), Some(f), Some(b)], Some(to)) = (all, of(t)) {
                    follow([&w, &n, &f], &b, by, to);
                }
            };
            each(|t| &mut t.pos, plus);
            each(|t| &mut t.scale, times);
            let all = [w, n, f, b].map(fields::turned);
            if let ([Some(w), Some(n), Some(f), Some(b)], Some(mut to)) = (all, fields::turned(t)) {
                let mut rot = to.rot;
                follow([&w.rot, &n.rot, &f.rot], &b.rot, plus, &mut rot);
                if rot != to.rot {
                    to.set_rot(rot);
                    back(&mut to, &b);
                    t.set_rotation(&to);
                }
            }
        });
    }
}

/// `to` where `base` was, moved as `now` is from `from`, for the axes that
/// moved.
fn follow(
    [was, now, from]: [&[f32; 3]; 3],
    base: &[f32; 3],
    by: fn(f32, f32, f32) -> f32,
    to: &mut [f32; 3],
) {
    for i in 0..3 {
        if was[i] != now[i] {
            to[i] = by(base[i], now[i], from[i]);
        }
    }
}

/// With the angles it had, a rotation is the one it was, to the bit.
fn back(t: &mut Transform, base: &Transform) {
    if t.rot.map(f32::to_bits) == base.rot.map(f32::to_bits) {
        t.quat = base.quat;
    }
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
    // (Nothing is so many times larger than nothing.)
    if from == 0.0 {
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
    new.particles = e
        .particles
        .as_ref()
        .map(|p| ParticlesComponent::new(&p.effect));
    new.camera = e.camera.map(|_| Default::default());
    new.character = e.character.as_ref().map(|_| Default::default());
    new.outline = e.outline.as_ref().map(|_| OutlineComponent::default());
    new.decal = e
        .decal
        .as_ref()
        .map(|d| crate::dress::new_decal(&d.material));
    new.anim_graph = e.anim_graph.as_ref().map(|g| AnimGraphComponent {
        graph: g.graph.clone(),
        state: None,
        params: Default::default(),
        root_motion: true,
    });
    new.foliage = e.foliage.as_ref().map(|f| FoliageDef {
        rules: f.rules.clone(),
        area: FoliageArea::Box(FOLIAGE_BOX),
        density: 1.0,
        seed: None,
        paint: None,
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
    if let (Some(f), Some(l)) = (&e.foliage, &mut like.foliage) {
        l.area = match &f.area {
            FoliageArea::Box(_) => FoliageArea::Box(FOLIAGE_BOX),
            FoliageArea::Mesh(m) => FoliageArea::Mesh(m.clone()),
            FoliageArea::Map { file, .. } => FoliageArea::Map {
                file: file.clone(),
                size: FOLIAGE_MAP,
            },
        };
    }
    [new, like]
}

/// The size of a new box of plants, and of a new density map.
pub const FOLIAGE_BOX: [f32; 3] = [8.0, 2.0, 8.0];
pub const FOLIAGE_MAP: [f32; 2] = [8.0, 8.0];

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
    VisComponent::cell([8.0, 4.0, 8.0])
}

/// A new doorway between two rooms.
pub fn portal(a: String, b: String) -> VisComponent {
    VisComponent::portal([1.5, 2.5, 0.2], a, b)
}

/// The fields that name something or say which one an entity is: a new one has
/// none to be put back to, and a reset leaves them alone.
const NO_DEFAULT: [&str; 17] = [
    "visible",
    "tags",
    "model.path",
    "sprite.path",
    "prefab",
    "prefab.path",
    "sound.path",
    "particles.effect",
    "collider.shape.mesh",
    "vis.a",
    "vis.b",
    "platforms",
    "anim_graph.graph",
    "decal.material",
    "foliage.rules",
    "foliage.area.mesh",
    "foliage.area.file",
];

/// Whether [`reset`] can put the field at `at` of a component back.
pub fn has_default(at: At) -> bool {
    NO_DEFAULT.iter().all(|path| At::of(path) != at)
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
