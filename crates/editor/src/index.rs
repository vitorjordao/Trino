//! What the views look up in the resolved scene on every frame (issue #329):
//! who is under the pointer or inside a box, what the selection covers, what
//! has a mark of its own. An item is most of a kilobyte: walking over ten
//! thousand of them a few times takes longer than the rest of a still frame.
//! Here each has the few numbers that say whether a frame has anything to do
//! with it, and only the ones that do are looked at.

use std::collections::BTreeMap;
use std::ops::Range;

use eframe::egui::{Pos2, Rect};
use trino_core::{ModelId, Vec3};
use trino_scene::{DrawItem, ModelBounds, Resolved, Scene};

use crate::gizmo::{self, Proj};
use crate::kept::Work;
use crate::tools::Look;

/// The box of a model of the project (`Project::bounds_of`).
pub type Models<'a> = &'a dyn Fn(ModelId) -> Option<ModelBounds>;

/// What an item is, as bits.
pub type Kinds = u16;
/// A model of the project: a ray can hit it.
pub const MODEL: Kinds = 1;
/// A true empty (no model, sprite, prefab or children): it has a pin.
pub const PIN: Kinds = 1 << 1;
/// A collider or a character's body.
pub const COLLIDER: Kinds = 1 << 2;
pub const LIGHT: Kinds = 1 << 3;
pub const PROPS: Kinds = 1 << 4;
/// A cell or a portal.
pub const VOLUME: Kinds = 1 << 5;
/// An animation graph poses it.
pub const GRAPH: Kinds = 1 << 6;
/// Water or a liquid.
pub const FLOWS: Kinds = 1 << 7;
/// A texture that scrolls.
pub const SCROLLS: Kinds = 1 << 8;
/// It plays a particle effect.
pub const EFFECT: Kinds = 1 << 9;
pub const CAMERA: Kinds = 1 << 10;
/// A model an animation moves, out of the box it rests in.
pub const POSED: Kinds = 1 << 11;
/// What shows more while it is selected: a light's reach, a block's gizmos, what a
/// camera takes in.
const TOLD: Kinds = LIGHT | PROPS | CAMERA;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    kinds: Kinds,
    origin: Vec3,
    /// A ball around the model (`reach` its radius), for the rays that miss.
    center: Vec3,
    reach: f32,
    /// The same around the collider (without one, `reach` is negative).
    solid: (Vec3, f32),
}

impl Entry {
    fn of(item: &DrawItem, scene: &Scene, models: Models) -> Entry {
        let origin = gizmo::translation(&item.matrix);
        let model = item.model.as_ref().and_then(|(id, _)| models(*id));
        let ball = |(lo, hi): ModelBounds| {
            let [lo, hi] = [lo, hi].map(|[x, y, z]| Vec3::new(x, y, z));
            // (As thick as `ray_obb` makes a flat one, and some more.)
            let half = (hi - lo) * 0.5 + Vec3::new(0.011, 0.011, 0.011);
            let reach = half.dot(half).sqrt() * item.matrix.max_stretch();
            (item.matrix.transform_point((lo + hi) * 0.5), reach * 1.001)
        };
        let posed = item.params.anim.is_some() || item.anim_graph.is_some();
        let (center, mut reach) = model.map_or((origin, 0.0), ball);
        // (A limb goes past the ball of the pose it rests in.)
        if posed {
            reach *= 2.0;
        }
        let solid = item.collider.as_ref().map(solid_box);
        let pin = item.model.is_none()
            && item.sprite.is_none()
            && !item.from_prefab
            && scene
                .get(&item.owner)
                .is_some_and(|e| e.prefab.is_none() && e.children.is_empty());
        let bits = [
            (MODEL, model.is_some()),
            (PIN, pin),
            (
                COLLIDER,
                item.collider.is_some() || item.character.is_some(),
            ),
            (LIGHT, item.light.is_some()),
            (PROPS, item.props.is_some()),
            (VOLUME, item.vis.is_some()),
            (GRAPH, item.anim_graph.is_some()),
            (FLOWS, item.params.water.is_some() || item.liquid.is_some()),
            (SCROLLS, item.params.uv_scroll != Default::default()),
            (EFFECT, item.particles.is_some()),
            (CAMERA, item.camera.is_some()),
            (POSED, model.is_some() && posed),
        ];
        Entry {
            kinds: bits.iter().filter(|b| b.1).map(|b| b.0).sum(),
            origin,
            center,
            reach,
            solid: solid.map_or((origin, -1.0), ball),
        }
    }
}

/// Can the ray from `o` along `d` (of length 1) meet what is inside the ball
/// around `center`? (Not a number: it can.)
fn near((center, reach): (Vec3, f32), o: Vec3, d: Vec3) -> bool {
    let to = center - o;
    let along = to.dot(d);
    let off = to.dot(to) - along * along;
    // (What a sum of squares that large loses in an `f32`.)
    let lost = to.dot(to) * 1e-5;
    let most = reach * reach + lost;
    off <= most || (off - most).is_nan()
}

/// The box a collider is picked by, in its entity's space.
fn solid_box(c: &trino_core::Collider) -> ModelBounds {
    let b = c.local_aabb();
    let v = |p: Vec3| [p.x, p.y, p.z];
    (v(b.min), v(b.max))
}

/// What a ray meets by the boxes alone: items, each with how far along the
/// ray it is, nearest first.
#[derive(Debug, Default, PartialEq)]
pub struct Under {
    /// The pins whose circle the pointer is in.
    pub pins: Vec<(f32, usize)>,
    /// The items whose model, or collider, has a box the ray enters.
    pub boxes: Vec<(f32, usize)>,
}

#[derive(Default)]
pub struct Index {
    entries: Vec<Entry>,
    /// The kinds there are.
    any: Kinds,
    /// Each cell's physics, in a scene that has cells or portals.
    cells: BTreeMap<u8, [usize; 3]>,
    /// The selected entities, the active one first, and each one's items.
    selection: Vec<Vec<usize>>,
    /// The instances that had their parts open: with them, a path is another
    /// entity's.
    open: Vec<Vec<usize>>,
    parts: Vec<Range<usize>>,
    /// The items of them that show more for being selected: [`TOLD`], each
    /// once, in the scene's order.
    told: Vec<usize>,
    /// Which of the selections since it began this is.
    chosen: u64,
}

impl Index {
    /// Take in what `work` did to `resolved`.
    pub fn follow(&mut self, work: &Work, resolved: &Resolved, scene: &Scene, models: Models) {
        let items = &resolved.items;
        let entry = |item| Entry::of(item, scene, models);
        match work {
            Work::Clocks => return,
            Work::Parts(parts) => {
                for part in parts {
                    let new = items[part.clone()].iter().map(entry);
                    for (slot, new) in self.entries[part.clone()].iter_mut().zip(new) {
                        *slot = new;
                    }
                }
                self.tell();
            }
            Work::All => {
                self.entries.clear();
                self.entries.extend(items.iter().map(entry));
                self.selection.clear();
                self.open.clear();
                self.parts.clear();
                self.told.clear();
            }
        }
        self.any = self.entries.iter().fold(0, |any, e| any | e.kinds);
        self.cells = match self.has(VOLUME) {
            true => crate::viewport::cell_physics(resolved),
            false => BTreeMap::new(),
        };
        #[cfg(test)]
        if items.len() <= crate::kept::CHECKED {
            assert!(self.entries.iter().copied().eq(items.iter().map(entry)));
        }
    }

    /// The selection is `active` and `extra`.
    pub fn select(
        &mut self,
        resolved: &Resolved,
        open: &[Vec<usize>],
        active: Option<&[usize]>,
        extra: &[Vec<usize>],
    ) {
        let now = active.into_iter().chain(extra.iter().map(|p| p.as_slice()));
        if self.open == open && self.selection.iter().map(|p| p.as_slice()).eq(now.clone()) {
            return;
        }
        self.open = open.to_vec();
        self.selection = now.map(|p| p.to_vec()).collect();
        // One after the other in the order of the tree: thousands of searches
        // from the start would each go all over the memory.
        let mut order: Vec<usize> = (0..self.selection.len()).collect();
        order.sort_by(|a, b| self.selection[*a].cmp(&self.selection[*b]));
        self.chosen += 1;
        self.parts = vec![0..0; order.len()];
        let mut from = 0;
        for n in order {
            self.parts[n] = resolved.under_from(from, &self.selection[n]);
            from = self.parts[n].start;
        }
        self.tell();
    }

    fn tell(&mut self) {
        let mut told = std::mem::take(&mut self.told);
        told.clear();
        told.extend(self.parts.iter().cloned().flatten());
        told.retain(|i| self.is(*i, TOLD));
        told.sort_unstable();
        told.dedup();
        self.told = told;
    }

    /// Each selected entity's items, the active one's first.
    pub fn parts(&self) -> &[Range<usize>] {
        &self.parts
    }

    /// Another number whenever [`parts`](Self::parts) may be others.
    pub fn chosen(&self) -> u64 {
        self.chosen
    }

    /// The items of the selection that are one of `kinds` ([`TOLD`]), each
    /// once, in the scene's order.
    pub fn picked(&self, kinds: Kinds) -> impl Iterator<Item = usize> + '_ {
        let told = self.told.iter().copied();
        told.filter(move |i| self.is(*i, kinds))
    }

    pub fn is(&self, i: usize, kinds: Kinds) -> bool {
        self.entries[i].kinds & kinds != 0
    }

    /// Every item that is one of `kinds`, in the scene's order.
    pub fn all(&self, kinds: Kinds) -> impl Iterator<Item = usize> + '_ {
        let is = move |(_, e): &(usize, &Entry)| e.kinds & kinds != 0;
        self.entries.iter().enumerate().filter(is).map(|(i, _)| i)
    }

    pub fn has(&self, kinds: Kinds) -> bool {
        self.any & kinds != 0
    }

    pub fn origin(&self, i: usize) -> Vec3 {
        self.entries[i].origin
    }

    pub fn cell_physics(&self) -> &BTreeMap<u8, [usize; 3]> {
        &self.cells
    }

    /// What a click at `pos` may be on: the pins it is in the circle of, and
    /// the items whose model, or where only the colliders show, collider, has a
    /// box the ray enters. The model of an item `gone` from the picture is not
    /// there. `posed` says where the ray enters the bound of a model an
    /// animation moves ([`POSED`]). What is drawn inside a box decides
    /// (`viewport/picking.rs`).
    #[allow(clippy::too_many_arguments)]
    pub fn under(
        &self,
        proj: &Proj,
        items: &[DrawItem],
        models: Models,
        look: Look,
        gone: &dyn Fn(usize) -> bool,
        posed: &dyn Fn(usize) -> Option<f32>,
        pinned: &dyn Fn(usize) -> bool,
        pos: Pos2,
    ) -> Under {
        let mut under = Under::default();
        if !proj.rect.contains(pos) {
            return under;
        }
        let (o, d) = proj.ray(pos);
        let solids = look == Look::Colliders;
        for (i, e) in self.entries.iter().enumerate() {
            let met = |(lo, hi)| gizmo::ray_obb(o, d, &items[i].matrix, lo, hi);
            if e.kinds & PIN != 0
                && pinned(i)
                && let Some(s) = proj.project(e.origin)
                && (s - pos).length() < 10.0
            {
                under.pins.push((proj.depth(e.origin), i));
                continue;
            }
            let mut t = None;
            if solids && e.solid.1 >= 0.0 && near(e.solid, o, d) {
                t = items[i].collider.as_ref().map(solid_box).and_then(met);
            }
            if !solids && e.kinds & MODEL != 0 && near((e.center, e.reach), o, d) {
                t = if e.kinds & POSED != 0 {
                    posed(i)
                } else {
                    let model = items[i].model.as_ref();
                    model.and_then(|(id, _)| models(*id)).and_then(met)
                };
                t = t.filter(|_| !gone(i));
            }
            if let Some(t) = t {
                under.boxes.push((t, i));
            }
        }
        // (Stable: of two as far, the first in the scene.)
        under.pins.sort_by(|a, b| a.0.total_cmp(&b.0));
        under.boxes.sort_by(|a, b| a.0.total_cmp(&b.0));
        under
    }

    /// The entities a box select takes: those whose origin shows inside
    /// `rect`, nearest the eye first (the first becomes the active one), but
    /// for the models `gone` from the picture.
    pub fn inside(
        &self,
        proj: &Proj,
        items: &[DrawItem],
        gone: &dyn Fn(usize) -> bool,
        rect: Rect,
    ) -> Vec<Vec<usize>> {
        let mut hits: Vec<(f32, usize)> = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if let Some(p) = proj.project(e.origin)
                && rect.contains(p)
                && !(e.kinds & MODEL != 0 && gone(i))
                // (An instance's parts have its owner, and come in a row.)
                && hits.last().is_none_or(|(_, last)| items[*last].owner != items[i].owner)
            {
                hits.push((proj.depth(e.origin), i));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let owner = |(_, i): (f32, usize)| items[i].owner.clone();
        hits.into_iter().map(owner).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::{Dice, world};
    use trino_core::Camera3;
    use trino_scene::resolve;

    fn models(id: ModelId) -> Option<ModelBounds> {
        let at = |path: &str| ModelId(trino_core::asset_id(path)) == id;
        (at("models/crate") || at("models/lamp")).then_some(([-0.5, 0.0, -1.0], [0.5, 0.0, 1.0]))
    }

    /// `Index::under` looking at every item.
    fn under(
        proj: &Proj,
        items: &[DrawItem],
        look: Look,
        pin: impl Fn(usize) -> bool,
        at: Pos2,
    ) -> Under {
        let (o, d) = proj.ray(at);
        let mut all = Under::default();
        for (i, item) in items.iter().enumerate() {
            let p = gizmo::translation(&item.matrix);
            let circle = |s: Pos2| (s - at).length() < 10.0;
            if pin(i) && proj.project(p).is_some_and(circle) {
                all.pins.push((proj.depth(p), i));
                continue;
            }
            let bounds = match look {
                Look::Colliders => item.collider.as_ref().map(solid_box),
                _ => item.model.as_ref().and_then(|(id, _)| models(*id)),
            };
            let t = bounds.and_then(|(lo, hi)| gizmo::ray_obb(o, d, &item.matrix, lo, hi));
            all.boxes.extend(t.map(|t| (t, i)));
        }
        all.pins.sort_by(|a, b| a.0.total_cmp(&b.0));
        all.boxes.sort_by(|a, b| a.0.total_cmp(&b.0));
        all
    }

    /// From many places, onto a scene that is edited all along: a click, a
    /// box and the selection give what looking at every item gives.
    #[test]
    fn a_lookup_finds_what_a_walk_over_everything_does() {
        let mut dice = Dice::new(7);
        let w = world();
        let mut scene = w.scene.clone();
        let (mut hits, mut boxed, mut solid) = (0, 0, 0);
        for round in 0..90 {
            let path = dice.path(&scene);
            w.change(scene.get_mut(&path).unwrap(), &mut dice);
            w.arrange(&mut scene, &mut dice);
            let resolved = resolve(&scene, &w.lib, 0.0);
            let items = &resolved.items;
            let mut index = Index::default();
            index.follow(&Work::All, &resolved, &scene, &models);
            let camera = Camera3 {
                eye: Vec3::new(dice.roll(80) as f32 - 10.0, 1.0 + dice.roll(9) as f32, -8.0),
                target: Vec3::new(dice.roll(60) as f32, 0.0, 2.0),
                ..Camera3::DEFAULT
            };
            let view = Rect::from_min_max(Pos2::new(10.0, 20.0), Pos2::new(650.0, 500.0));
            let proj = Proj::new(&camera, (640, 480), view);
            let look = [Look::Shaded, Look::Wireframe, Look::Colliders][round % 3];
            for _ in 0..200 {
                let at = Pos2::new(10.0 + dice.roll(640) as f32, 20.0 + dice.roll(480) as f32);
                let none = |_: usize| None;
                let found = index.under(
                    &proj,
                    items,
                    &models,
                    look,
                    &|_| false,
                    &none,
                    &|_| true,
                    at,
                );
                assert_eq!(found, under(&proj, items, look, |i| index.is(i, PIN), at));
                let hit = !found.pins.is_empty() || !found.boxes.is_empty();
                hits += usize::from(hit);
                solid += usize::from(hit && look == Look::Colliders);
            }
            let corner = Pos2::new(dice.roll(600) as f32, dice.roll(400) as f32);
            let rect = Rect::from_two_pos(corner, Pos2::new(400.0, 300.0));
            let mut all: Vec<Vec<usize>> = Vec::new();
            for item in items {
                let p = proj.project(gizmo::translation(&item.matrix));
                if p.is_some_and(|p| rect.contains(p)) && !all.contains(&item.owner) {
                    all.push(item.owner.clone());
                }
            }
            let mut inside = index.inside(&proj, items, &|_| false, rect);
            boxed += inside.len();
            let extra = inside.clone();
            inside.sort();
            assert_eq!(inside, all);

            let active = dice.path(&scene);
            index.select(&resolved, &[], Some(&active), &extra);
            let under = |p: &[usize], i: usize| items[i].owner.starts_with(p);
            for (path, part) in std::iter::once(&active).chain(&extra).zip(index.parts()) {
                assert!((0..items.len()).all(|i| under(path, i) == part.contains(&i)));
            }
            let covered = |i: &usize| extra.iter().chain([&active]).any(|p| under(p, *i));
            let lights = |i: &usize| items[*i].light.is_some();
            let lit: Vec<usize> = (0..items.len()).filter(covered).filter(lights).collect();
            assert!(index.picked(LIGHT).eq(lit));
            // One of them edited since, and nothing else resolved.
            let Some(at) = index.parts()[0].clone().next() else {
                continue;
            };
            let mut resolved = resolved.clone();
            let light = resolved.items[at].light.take();
            resolved.items[at].light = match light {
                Some(_) => None,
                None => Some(trino_scene::LightComponent::default().core()),
            };
            let part = std::iter::once(at..at + 1).collect();
            index.follow(&Work::Parts(part), &resolved, &scene, &models);
            let is = index.picked(LIGHT).any(|i| i == at);
            assert_eq!(is, resolved.items[at].light.is_some());
        }
        assert!(hits > 500 && boxed > 300, "{hits} hits, {boxed} boxed");
        assert!(solid > 100, "{solid} colliders");
    }
}
