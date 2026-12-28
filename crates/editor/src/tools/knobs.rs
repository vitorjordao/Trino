//! The Shape tool (T; issue #331, ADR 0102): dots on what the selected
//! entity's numbers draw, its collider, its light and the props its schema
//! has a gizmo for, and on the sun when nothing is selected, where the
//! Inspector shows the scene. Dragging one writes the number the Inspector
//! shows.
//!
//! A path has a dot on each of its points. **Shift** and a press on its line
//! put a new one there, which goes with the mouse while the button is down;
//! **Ctrl + click** on a point takes it out, as in Unity's 2D colliders and
//! Blender's Curve Pen, and so does **Delete** with the mouse on it.
//!
//! A dot is there for a number the file has: an instance's own values, not
//! its prefab's, and no center for a field without an offset. One on a line
//! seen end on is faint and stays where it is. Nothing here runs with another
//! tool, or beyond the sun's one dot with no selection.

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::PI;
use std::path::PathBuf;

use eframe::egui::{self, Color32, Pos2, Stroke, Vec2};
use trino_core::{LightKind, LocalLight, Mat34, Vec3};
use trino_scene::schema::{FieldSchema, GizmoShape, KindSchema};
use trino_scene::{
    ColliderComponent, ColliderOverride, DrawItem, Entity, LightComponent, LightKindDef, PropField,
    PropValue, PropsComponent, Scene, ShapeDef,
};

use super::drag::label;
use super::handle::{self, Along, PointDrag};
use super::points::{OnLine, Points};
use super::snap::Snap;
use super::targets::{self, Targets};
use super::volume::{AXES, Form, Limits, Part, Volume, held, tidy};
use super::{Held, Tools, prop_gizmo, turn};
use crate::gizmo::Proj;
use crate::ops;
use crate::theme::c;
use crate::viewport::ViewInput;

/// The reach a light may have, and a spot's outer half-angle: the
/// Inspector's.
const REACH: (f32, f32) = (0.05, 1000.0);
const CONE: (f32, f32) = (1.0, 90.0);
/// Dots as near as this are one place: which one is meant is said by the way
/// the mouse goes, less than 32 degrees off the dot's own (the cosine).
const ONE_PLACE_PX: f32 = 2.0;
const ITS_WAY: f32 = 0.85;
/// How far the mouse goes before that is said.
const SAID_PX: f32 = 4.0;
/// How far the sun's dot is from what the view looks at, on the screen.
pub const SUN_PX: f32 = 120.0;

/// Whose numbers they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The entity's own.
    Own,
    /// What an instance gives a part of its prefab: which override.
    Part(usize),
}

/// The new numbers.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Collider(ColliderComponent),
    Light(LightComponent),
    /// Fields of one list of them: which of the entity's blocks, in order; of
    /// an override 0 is its `props`, and then come its `blocks`.
    Props(usize, Vec<(String, PropValue)>),
    /// The way the scene's sun shines.
    Sun([f32; 3]),
}

/// What a drag changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    /// The entity; of no use to the sun.
    pub path: Vec<usize>,
    pub place: Place,
    pub value: Value,
}

/// The list of fields a prop of `e` is in, and whether the last of two with
/// one key is the one that counts (the first does in a block, as the game
/// reads it).
fn fields(e: &mut Entity, place: Place, list: usize) -> Option<(&mut [PropField], bool)> {
    let fields = match place {
        Place::Own => return Some((&mut e.blocks_mut().nth(list)?.fields, false)),
        Place::Part(i) => {
            let o = e.prefab.as_mut()?.overrides.get_mut(i)?;
            match list.checked_sub(1) {
                None => &mut o.props,
                Some(block) => &mut o.blocks.get_mut(block)?.fields,
            }
        }
    };
    Some((fields, true))
}

impl Edit {
    pub fn apply(self, scene: &mut Scene) {
        if let Value::Sun(dir) = self.value {
            scene.environment.light.dir = dir;
            return;
        }
        let Some(e) = scene.get_mut(&self.path) else {
            return;
        };
        match (self.value, self.place) {
            (Value::Props(list, values), place) => {
                let Some((fields, last)) = fields(e, place, list) else {
                    return;
                };
                for (key, value) in values {
                    let mut same = fields.iter_mut().filter(|f| f.key == key);
                    let f = if last { same.next_back() } else { same.next() };
                    if let Some(f) = f {
                        f.value = value;
                    }
                }
            }
            (Value::Collider(c), Place::Own) => e.collider = Some(c),
            (Value::Collider(c), Place::Part(i)) => {
                let instance = e.prefab.as_mut();
                if let Some(o) = instance.and_then(|p| p.overrides.get_mut(i)) {
                    o.collider = Some(ColliderOverride::Replace(c));
                }
            }
            (Value::Light(l), Place::Own) => e.light = Some(l),
            (Value::Light(_), Place::Part(_)) | (Value::Sun(_), _) => {}
        }
    }
}

/// Something with dots, and its numbers now.
#[derive(Clone, Debug, PartialEq)]
struct Thing {
    place: Place,
    kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Collider {
        def: ColliderComponent,
        volume: Volume,
        /// Its shape, where the file does not say it (the model's box).
        model: Option<Volume>,
    },
    Prop {
        /// Which list of fields it is in ([`Value::Props`]), and its kind.
        block: (usize, String),
        key: String,
        name: String,
        color: Color32,
        /// The key of its offset, if the file has one to change.
        offset: Option<String>,
        volume: Volume,
        limits: Limits,
    },
    Path {
        /// As of a `Prop`.
        block: (usize, String),
        key: String,
        name: String,
        color: Color32,
        points: Points,
        limits: (f32, f32),
    },
    Light {
        def: LightComponent,
        lit: LocalLight,
    },
    Sun {
        /// What it shines on, and how far from there the dot is.
        about: Vec3,
        far: f32,
        dir: [f32; 3],
    },
}

/// What of a thing a dot changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dot {
    Of(Part),
    /// A point of a path.
    At(usize),
    /// How far a light reaches, by its end this way.
    Reach(Vec3),
    /// A spot's cone, where it ends or where it is at its full strength, by
    /// its edge on this side.
    Cone {
        outer: bool,
        side: Vec3,
    },
    Sun,
}

/// Two directions square to `dir` and to one another.
pub fn across(dir: Vec3) -> (Vec3, Vec3) {
    let side = if dir.y.abs() < 0.9 { AXES[1] } else { AXES[0] };
    let u = side.cross(dir).normalized();
    (u, dir.cross(u))
}

/// The way the sun shines as azimuth and elevation, degrees.
pub fn sun_angles(dir: [f32; 3]) -> (f32, f32) {
    let [x, y, z] = dir;
    let len = (x * x + y * y + z * z).sqrt().max(1e-6);
    let elevation = (-y / len).clamp(-1.0, 1.0).asin();
    (x.atan2(z).to_degrees(), elevation.to_degrees())
}

pub fn sun_dir(azimuth: f32, elevation: f32) -> [f32; 3] {
    let (a, e) = (azimuth.to_radians(), elevation.to_radians());
    [e.cos() * a.sin(), -e.sin(), e.cos() * a.cos()]
}

/// A schema's limits as `f32`s, nothing below `least`.
fn limits(f: Option<&FieldSchema>, least: f32) -> (f32, f32) {
    let lo = f.and_then(|f| f.min).map_or(least, |v| v as f32);
    let hi = f.and_then(|f| f.max).map_or(f32::MAX, |v| v as f32);
    (lo.max(least), hi)
}

/// A collider's dots: `frame` is the entity's matrix and `item` what it
/// resolved to.
fn collider(def: &ColliderComponent, frame: Mat34, item: &DrawItem) -> Kind {
    let form = match def.shape {
        ShapeDef::Box { size } | ShapeDef::Ramp { size, .. } => Form::Box(size),
        ShapeDef::Sphere { radius } => Form::Ball(radius),
        ShapeDef::Capsule { radius, height } => Form::Capsule { radius, height },
        ShapeDef::Auto | ShapeDef::Mesh(_) => Form::Place,
    };
    let mut volume = Volume {
        form,
        center: def.offset,
        frame,
    };
    let mut model = None;
    if form == Form::Place
        && let Some(is) = &item.collider
    {
        let half = is.local_aabb().half();
        model = Some(Volume {
            form: Form::Box([half.x * 2.0, half.y * 2.0, half.z * 2.0]),
            center: [is.offset.x, is.offset.y, is.offset.z],
            frame: item.matrix,
        });
        // (The offset is from the middle of the model's box: its space
        // begins there.)
        let from = volume.at(Part::Center);
        let by = item.matrix.transform_point(is.offset) - from;
        for (row, by) in volume.frame.m.iter_mut().zip([by.x, by.y, by.z]) {
            row[3] += by;
        }
    }
    Kind::Collider {
        def: def.clone(),
        volume,
        model,
    }
}

/// The dots of the field `f`, one of those the file has there (`own`), of
/// the `block` that `item` resolved to.
fn prop(
    kind: &KindSchema,
    block: &PropsComponent,
    own: &[PropField],
    f: &PropField,
    item: &DrawItem,
    (place, list): (Place, usize),
) -> Option<Thing> {
    let s = kind.field(&f.key)?;
    let g = s.gizmo.as_ref()?;
    // (An override of another type than the prefab's changes nothing.)
    if block.get(&f.key)?.ty() != f.value.ty() {
        return None;
    }
    if let (GizmoShape::Path, PropValue::Vec3s(points)) = (g.shape, &f.value) {
        return Some(Thing {
            place,
            kind: Kind::Path {
                block: (list, block.kind.clone()),
                key: f.key.clone(),
                name: prop_gizmo::label(g, &f.key).to_string(),
                color: prop_gizmo::color(g),
                points: prop_gizmo::points(g, points, &block.fields, &item.matrix),
                limits: limits(Some(s), f32::MIN),
            },
        });
    }
    let volume = prop_gizmo::volume(g, &f.value, &block.fields, &item.matrix)?;
    let point = g.shape == GizmoShape::Point;
    let offset = g
        .offset
        .clone()
        .filter(|key| !point && prop_gizmo::offset(g, own).is_some() && kind.field(key).is_some());
    let of_center = if point {
        Some(s)
    } else {
        offset.as_ref().and_then(|key| kind.field(key))
    };
    Some(Thing {
        place,
        kind: Kind::Prop {
            block: (list, block.kind.clone()),
            key: f.key.clone(),
            name: prop_gizmo::label(g, &f.key).to_string(),
            color: prop_gizmo::color(g),
            offset,
            volume,
            limits: Limits {
                size: limits(Some(s), 0.0),
                center: limits(of_center, f32::MIN),
            },
        },
    })
}

/// The items of the entity at `path`, its own and its prefab's parts. (They
/// are in the order of their owners: nothing reads the whole scene.)
pub fn items_of<'a>(items: &'a [DrawItem], path: &[usize]) -> &'a [DrawItem] {
    let from = items.partition_point(|i| i.owner.as_slice() < path);
    let rest = &items[from..];
    &rest[..rest.partition_point(|i| i.owner == path)]
}

/// Everything with dots: the selected entity's, else the sun shining on
/// `about`.
fn things(input: &ViewInput, proj: &Proj, about: Vec3) -> Vec<Thing> {
    let mut out = Vec::new();
    let Some(path) = input.selected else {
        // (A prefab has no sun of its own.)
        if input.extra.is_empty() && !input.prefab {
            out.push(Thing {
                place: Place::Own,
                kind: Kind::Sun {
                    about,
                    far: proj.world_per_px(about, SUN_PX),
                    dir: input.scene.environment.light.dir,
                },
            });
        }
        return out;
    };
    let mut items = items_of(&input.resolved.items, path).iter();
    let (Some(e), Some(item)) = (input.scene.get(path), items.next()) else {
        return out;
    };
    if let Some(def) = &e.collider {
        // (Its own matrix, not a platform variant's: the numbers are of it.)
        let frame = crate::ops::world_matrix(input.scene, path).unwrap_or(item.matrix);
        out.push(Thing {
            place: Place::Own,
            kind: collider(def, frame, item),
        });
    }
    if let (Some(def), Some(light)) = (&e.light, &item.light) {
        out.push(Thing {
            place: Place::Own,
            kind: Kind::Light {
                def: def.clone(),
                lit: light.at(&item.matrix),
            },
        });
    }
    if let Some(schema) = input.props_schema {
        for (list, (p, block)) in e.blocks().zip(item.blocks()).enumerate() {
            let Some(kind) = schema.kind(&p.kind) else {
                continue;
            };
            let mut seen = BTreeSet::new();
            // (Of a key written twice, the first: it is the one that is read.)
            let read = p.fields.iter().filter(|f| seen.insert(f.key.as_str()));
            out.extend(
                read.filter_map(|f| prop(kind, block, &p.fields, f, item, (Place::Own, list))),
            );
        }
    }
    out.extend(of_parts(input, e, items));
    out
}

/// The space the collider of an instance's part is in: not of the scale that
/// a variant for this platform gives the part, which colliders do not have.
fn part_frame(input: &ViewInput, instance: &Entity, below: &str, item: &DrawItem) -> Mat34 {
    let mut m = item.matrix;
    let Some(p) = &instance.prefab else { return m };
    let prefab = input.lib.prefabs.get(&p.path);
    let part = prefab.and_then(|f| trino_scene::prefab::find_by_name_path_ref(&f.root, below));
    let Some(part) = part else { return m };
    let variant = part.platforms.get(trino_scene::Target::Pc);
    let Some(drawn) = variant.and_then(|v| v.scale) else {
        return m;
    };
    let own = p
        .overrides
        .iter()
        .filter(|o| o.target.trim_matches('/') == below);
    let own = own.fold(part.transform, |t, o| o.transform.over(t)).scale;
    for row in &mut m.m {
        for k in (0..3).filter(|k| drawn[*k] != 0.0) {
            row[k] *= own[k] / drawn[k];
        }
    }
    m
}

/// What an instance gives its parts, which are below its prefab's root.
fn of_parts<'a>(
    input: &ViewInput,
    e: &'a Entity,
    items: impl Iterator<Item = &'a DrawItem>,
) -> Vec<Thing> {
    let mut out = Vec::new();
    let mut root = None;
    let mut parts = BTreeMap::new();
    let overrides = e.prefab.iter().flat_map(|p| &p.overrides).enumerate();
    for item in items.filter(|i| i.from_prefab && overrides.clone().next().is_some()) {
        let root = *root.get_or_insert(item.name.as_str());
        if let Some(below) = item.name.strip_prefix(root) {
            parts.entry(below.trim_start_matches('/')).or_insert(item);
        }
    }
    // Last to first: of two that say the same thing, the last has its way.
    let mut said = BTreeSet::new();
    for (i, o) in overrides.collect::<Vec<_>>().into_iter().rev() {
        let below = o.target.trim_matches('/');
        let Some(item) = parts.get(below) else {
            continue;
        };
        let place = Place::Part(i);
        if let Some(schema) = input.props_schema {
            let first = (0, item.blocks().next(), 0, &o.props);
            let named = o.blocks.iter().enumerate().map(|(k, b)| {
                let mut all = item.blocks().enumerate().filter(|(_, p)| p.kind == b.kind);
                let (at, block) = all.nth(b.nth).unzip();
                (at.unwrap_or_default(), block, k + 1, &b.fields)
            });
            let lists: Vec<_> = std::iter::once(first).chain(named).collect();
            for (at, block, list, own) in lists.into_iter().rev() {
                let Some((block, kind)) = block.and_then(|b| Some((b, schema.kind(&b.kind)?)))
                else {
                    continue;
                };
                for f in own.iter().rev() {
                    if said.insert((below, Some(at), f.key.as_str())) {
                        out.extend(prop(kind, block, own, f, item, (place, list)));
                    }
                }
            }
        }
        if let Some(over) = &o.collider
            && said.insert((below, None, ""))
            && let ColliderOverride::Replace(def) = over
        {
            let kind = collider(def, part_frame(input, e, below, item), item);
            out.push(Thing { place, kind });
        }
    }
    out.reverse();
    out
}

impl Thing {
    /// Its dots and where they are.
    fn dots(&self) -> Vec<(Dot, Vec3)> {
        match &self.kind {
            Kind::Collider { volume, .. } => {
                let parts = volume.parts().into_iter();
                parts.map(|p| (Dot::Of(p), volume.at(p))).collect()
            }
            Kind::Prop { volume, offset, .. } => {
                let center = offset.is_some() || volume.form == Form::Place;
                let parts = volume.parts().into_iter();
                parts
                    .filter(|p| center || *p != Part::Center)
                    .map(|p| (Dot::Of(p), volume.at(p)))
                    .collect()
            }
            Kind::Path { points, .. } => {
                let all = 0..points.points.len();
                all.map(|i| (Dot::At(i), points.at(i))).collect()
            }
            Kind::Light { lit, .. } => {
                let edge = |angle: f32, dir: Vec3, side: Vec3| {
                    lit.pos + (dir * angle.cos() + side * angle.sin()) * lit.radius
                };
                match lit.kind {
                    LightKind::Point => AXES
                        .into_iter()
                        .flat_map(|a| [a, a * -1.0])
                        .map(|a| (Dot::Reach(a), lit.pos + a * lit.radius))
                        .collect(),
                    LightKind::Spot { dir, inner, outer } => {
                        let (u, v) = across(dir);
                        let mut out = vec![(Dot::Reach(dir), lit.pos + dir * lit.radius)];
                        // (One that reaches nowhere has no cone to see.)
                        if lit.radius <= 0.0 {
                            return out;
                        }
                        // (The inner ones between the outer: a cone may be of
                        // one angle.)
                        let half = std::f32::consts::FRAC_1_SQRT_2;
                        for (outer, angle, u, v) in [
                            (true, outer, u, v),
                            (false, inner, (u + v) * half, (v - u) * half),
                        ] {
                            for side in [u, v, u * -1.0, v * -1.0] {
                                out.push((Dot::Cone { outer, side }, edge(angle, dir, side)));
                            }
                        }
                        out
                    }
                }
            }
            Kind::Sun { about, far, dir } => {
                let d = turn::unit(Vec3::new(dir[0], dir[1], dir[2]));
                vec![(Dot::Sun, *about - d * *far)]
            }
        }
    }

    /// What the dot at `at` may move on.
    fn along(&self, dot: Dot, at: Vec3, proj: &Proj) -> Along {
        match (dot, &self.kind) {
            (Dot::Of(p), Kind::Collider { volume, .. } | Kind::Prop { volume, .. }) => {
                volume.along(p, handle::screen(proj))
            }
            (Dot::At(_), _) => handle::screen(proj),
            (Dot::Reach(dir), _) => Along::Line(dir),
            (Dot::Cone { side, .. }, Kind::Light { lit, .. }) => {
                let LightKind::Spot { dir, .. } = lit.kind else {
                    return Along::Plane(proj.forward());
                };
                // The way the edge opens.
                let to = at - lit.pos;
                let opens = side * to.dot(dir) - dir * to.dot(side);
                Along::Line(turn::unit(opens))
            }
            _ => Along::Plane(proj.forward()),
        }
    }

    /// The way out of the thing that a dot goes. A center has none.
    fn out(&self, dot: Dot) -> Option<Vec3> {
        match (dot, &self.kind) {
            (
                Dot::Of(Part::Face(k, plus) | Part::Radius(k, plus)),
                Kind::Collider { volume, .. } | Kind::Prop { volume, .. },
            ) => volume.out(k, plus),
            (Dot::Reach(dir), _) => Some(dir),
            (Dot::Cone { side, .. }, _) => Some(side),
            _ => None,
        }
    }

    /// It with the dot taken to `to`.
    fn dragged(&self, dot: Dot, to: Vec3, snap: &Snap, both: bool) -> Thing {
        let mut out = self.clone();
        match (dot, &mut out.kind) {
            (Dot::Of(part), Kind::Collider { def, volume, .. }) => {
                *volume = volume.dragged(part, to, snap, both, &Limits::collider(volume.form));
                def.offset = volume.center;
                match (&mut def.shape, volume.form) {
                    (ShapeDef::Box { size } | ShapeDef::Ramp { size, .. }, Form::Box(now)) => {
                        *size = now;
                    }
                    (ShapeDef::Sphere { radius }, Form::Ball(now)) => *radius = now,
                    (
                        ShapeDef::Capsule { radius, height },
                        Form::Capsule {
                            radius: r,
                            height: h,
                        },
                    ) => (*radius, *height) = (r, h),
                    _ => {}
                }
            }
            (
                Dot::Of(part),
                Kind::Prop {
                    offset,
                    volume,
                    limits,
                    ..
                },
            ) => {
                // (With no center to change, both sides go.)
                let both = both || offset.is_none();
                *volume = volume.dragged(part, to, snap, both, limits);
            }
            (Dot::At(i), Kind::Path { points, limits, .. }) => {
                *points = points.moved(i, to, snap, *limits);
            }
            (Dot::Reach(dir), Kind::Light { def, lit }) => {
                // (Its length is near one, not one: seen in a long reach.)
                let v = turn::v3(dir);
                let far = turn::dot(turn::between(lit.pos, to), v) / turn::dot(v, v).max(1e-9);
                let far = tidy(f64::from(snap.length(far as f32)), 1.0);
                let far = held(far, REACH, lit.radius);
                if far != tidy(f64::from(lit.radius), 1.0) {
                    (def.radius, lit.radius) = (far, far);
                }
            }
            (Dot::Cone { outer, side }, Kind::Light { def, lit }) => {
                let to = to - lit.pos;
                if let (
                    LightKindDef::Spot { inner: i, outer: o },
                    LightKind::Spot {
                        dir,
                        inner: lit_i,
                        outer: lit_o,
                    },
                ) = (&mut def.kind, &mut lit.kind)
                {
                    let angle = snap.angle(to.dot(side).atan2(to.dot(*dir)).to_degrees());
                    let angle = ((f64::from(angle) * 100.0).round() / 100.0) as f32;
                    // As drawn: a hand-written one may be anything.
                    let drawn = o.max(0.0).min(CONE.1);
                    if outer {
                        *o = held(angle, CONE, drawn);
                        *i = i.min(*o);
                        *lit_o = o.to_radians();
                    } else {
                        *i = angle.max(0.0).min(drawn);
                    }
                    *lit_i = i.to_radians().max(0.0).min(*lit_o);
                }
            }
            (Dot::Sun, Kind::Sun { about, dir, .. }) => {
                let from = turn::unit(to - *about);
                let (a, e) = sun_angles([-from.x, -from.y, -from.z]);
                let [a, e] = [a, e].map(|v| {
                    if snap.on {
                        snap.angle(v)
                    } else {
                        (v * 10.0).round() / 10.0
                    }
                });
                *dir = sun_dir(a, e.clamp(-90.0, 90.0));
            }
            _ => {}
        }
        out
    }

    /// The path it is, with a new point at a place on its line, and the
    /// new one's dot.
    fn with(&self, on: &OnLine, snap: &Snap) -> Option<(Thing, Dot)> {
        let mut out = self.clone();
        let Kind::Path { points, limits, .. } = &mut out.kind else {
            return None;
        };
        let (now, new) = points.with(on, snap, *limits)?;
        *points = now;
        Some((out, Dot::At(new)))
    }

    /// The path it is, without the point of `dot`.
    fn without(&self, dot: Dot) -> Option<Thing> {
        let mut out = self.clone();
        match (dot, &mut out.kind) {
            (Dot::At(i), Kind::Path { points, .. }) => *points = points.without(i),
            _ => return None,
        }
        Some(out)
    }

    /// Is it the same number of the same place, whatever it is now?
    fn same(&self, other: &Thing) -> bool {
        self.place == other.place
            && match (&self.kind, &other.kind) {
                (
                    Kind::Prop {
                        block: a, key: k, ..
                    },
                    Kind::Prop {
                        block: b, key: l, ..
                    },
                )
                | (
                    Kind::Path {
                        block: a, key: k, ..
                    },
                    Kind::Path {
                        block: b, key: l, ..
                    },
                ) => a == b && k == l,
                (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
            }
    }

    /// Does the file say the same of both?
    fn says(&self, other: &Thing) -> bool {
        match (&self.kind, &other.kind) {
            (Kind::Collider { def: a, .. }, Kind::Collider { def: b, .. }) => a == b,
            (Kind::Light { def: a, .. }, Kind::Light { def: b, .. }) => a == b,
            (Kind::Sun { dir: a, .. }, Kind::Sun { dir: b, .. }) => a == b,
            (Kind::Prop { volume: a, .. }, Kind::Prop { volume: b, .. }) => a == b,
            (Kind::Path { points: a, .. }, Kind::Path { points: b, .. }) => a == b,
            _ => false,
        }
    }

    /// Its numbers, for the file: of a block, the ones `dot` changes. (All of
    /// them each time, changed or not: a drag that comes back puts back what
    /// it wrote.)
    fn value(&self, dot: Dot) -> Value {
        match &self.kind {
            Kind::Collider { def, .. } => Value::Collider(def.clone()),
            Kind::Light { def, .. } => Value::Light(def.clone()),
            Kind::Sun { dir, .. } => Value::Sun(*dir),
            Kind::Path {
                block, key, points, ..
            } => {
                let points = PropValue::Vec3s(points.points.clone());
                Value::Props(block.0, vec![(key.clone(), points)])
            }
            Kind::Prop {
                block,
                key,
                offset,
                volume,
                ..
            } => {
                let mut out = Vec::new();
                if dot != Dot::Of(Part::Center) {
                    match volume.form {
                        Form::Ball(r) => out.push((key.clone(), PropValue::F32(r))),
                        Form::Box(size) => out.push((key.clone(), PropValue::Vec3(size))),
                        _ => {}
                    }
                }
                // (A point is its own center. A radius moves none.)
                let center = match volume.form {
                    Form::Place => Some(key),
                    Form::Ball(_) if dot != Dot::Of(Part::Center) => None,
                    _ => offset.as_ref(),
                };
                if let Some(key) = center {
                    out.push((key.clone(), PropValue::Vec3(volume.center)));
                }
                Value::Props(block.0, out)
            }
        }
    }

    fn color(&self) -> Color32 {
        match &self.kind {
            Kind::Collider { def, .. } if def.trigger => c::TRIGGER,
            Kind::Collider { .. } => c::COLLIDER,
            Kind::Prop { color, .. } | Kind::Path { color, .. } => *color,
            Kind::Light { .. } | Kind::Sun { .. } => c::LIGHT,
        }
    }

    /// The number a dot changes, as the Inspector has it.
    fn text(&self, dot: Dot) -> String {
        let place = |[x, y, z]: [f32; 3]| format!("{x:.2} {y:.2} {z:.2}");
        let of = |v: &Volume, part: Part| match (part, v.form) {
            (Part::Face(k, _), Form::Box(size)) => format!("{} {:.2}", ["X", "Y", "Z"][k], size[k]),
            (Part::Face(..), Form::Capsule { height, .. }) => format!("Height {height:.2}"),
            (Part::Radius(..), Form::Ball(r) | Form::Capsule { radius: r, .. }) => {
                format!("Radius {r:.2}")
            }
            _ => place(v.center),
        };
        match (dot, &self.kind) {
            (Dot::Of(p @ Part::Center), Kind::Collider { volume, .. }) => {
                format!("Offset {}", of(volume, p))
            }
            (Dot::Of(p), Kind::Collider { volume, .. }) => of(volume, p),
            (Dot::Of(p), Kind::Prop { name, volume, .. }) => format!("{name}: {}", of(volume, p)),
            (Dot::At(i), Kind::Path { name, points, .. }) => {
                format!("{name} {i}: {}", place(points.points[i]))
            }
            (Dot::Reach(_), Kind::Light { def, .. }) => format!("Reach {:.2} m", def.radius),
            (Dot::Cone { outer, .. }, Kind::Light { def, .. }) => match def.kind {
                LightKindDef::Spot { outer: o, .. } if outer => format!("Cone {o:.1}°"),
                LightKindDef::Spot { inner, .. } => format!("Inner {inner:.1}°"),
                LightKindDef::Point => String::new(),
            },
            (Dot::Sun, Kind::Sun { dir, .. }) => {
                let (a, e) = sun_angles(*dir);
                format!("Azimuth {a:.1}°  Elevation {e:.1}°")
            }
            _ => String::new(),
        }
    }

    /// Which point of which path a dot is: `stops 2`, as the Inspector counts
    /// them.
    fn point(&self, dot: Dot) -> String {
        match (dot, &self.kind) {
            (Dot::At(i), Kind::Path { name, .. }) => format!("{name} {i}"),
            _ => String::new(),
        }
    }

    /// Can the mouse take this dot anywhere, seen from here?
    fn can_go(&self, dot: Dot, at: Vec3, proj: &Proj) -> bool {
        handle::can_go(proj, at, self.along(dot, at, proj))
    }

    fn draw(&self, painter: &egui::Painter, proj: &Proj, hot: Option<Dot>) {
        let color = self.color();
        let line = |a: Vec3, b: Vec3, s: Stroke| crate::viewport::line(painter, proj, a, b, s);
        match &self.kind {
            Kind::Collider { volume, model, .. } => {
                let stroke = Stroke::new(1.4, color);
                for [a, b] in model.as_ref().unwrap_or(volume).lines() {
                    line(a, b, stroke);
                }
            }
            Kind::Sun { about, .. } => {
                for (_, at) in self.dots() {
                    if let (Some(p), Some(q)) = (proj.project(at), proj.project(*about)) {
                        painter.arrow(p, q - p, Stroke::new(1.6, color));
                    }
                }
            }
            // (The view draws the lines of these for any selection.)
            Kind::Prop { .. } | Kind::Path { .. } | Kind::Light { .. } => {}
        }
        for (dot, at) in self.dots() {
            let still = !self.can_go(dot, at, proj);
            let color = color.gamma_multiply(if still { 0.35 } else { 1.0 });
            handle::draw_dot(painter, proj, at, color);
            if hot == Some(dot)
                && let Some(p) = proj.project(at)
            {
                painter.circle_filled(p, handle::DOT_PX - 1.0, Color32::WHITE);
            }
        }
    }
}

/// A dot under the mouse.
struct Under {
    thing: usize,
    dot: Dot,
    /// Where it is, in the world and on the screen.
    at: Vec3,
    px: Pos2,
    /// See [`Thing::can_go`].
    goes: bool,
    /// Others are at the same place.
    shared: bool,
}

/// The dot that a press at `mouse` takes when the mouse then goes `way`: the
/// nearest that can go anywhere. Where several are at one place (a size of
/// zero, a small thing from far away) it is the one that goes that way, and
/// when none does a path's point, or a center. `points`: a path's points
/// alone, however near another dot is.
fn under(things: &[Thing], proj: &Proj, mouse: Pos2, way: Vec2, points: bool) -> Option<Under> {
    let is_point = |dot: Dot| matches!(dot, Dot::At(_));
    let mut all = Vec::new();
    for (thing, t) in things.iter().enumerate() {
        for (dot, at) in t.dots() {
            if (!points || is_point(dot))
                && handle::over_dot(proj, at, mouse)
                && let Some(px) = proj.project(at)
            {
                all.push(Under {
                    thing,
                    dot,
                    at,
                    px,
                    goes: t.can_go(dot, at, proj),
                    shared: false,
                });
            }
        }
    }
    if all.iter().any(|u| u.goes) {
        all.retain(|u| u.goes);
    }
    // (Of two as near, the first.)
    let far = |u: &Under| (u.px - mouse).length();
    let first = all.iter().min_by(|a, b| far(a).total_cmp(&far(b)))?.px;
    all.retain(|u| (u.px - first).length() < ONE_PLACE_PX);
    all.sort_by(|a, b| far(a).total_cmp(&far(b)));
    let shared = all.len() > 1 && all[0].goes;
    // (A path often begins where its entity's collider has its center. The
    // center is in the Inspector too, and has its dot back once the point is
    // elsewhere.)
    let point = all.iter().position(|u| is_point(u.dot));
    let mut meant = point.unwrap_or_default();
    if shared && way != Vec2::ZERO {
        let no_way = |u: &Under| things[u.thing].out(u.dot).is_none();
        let center = point.or_else(|| all.iter().position(no_way));
        meant = center.unwrap_or_default();
        let mut best = center.map_or(-1.0, |_| ITS_WAY);
        // How much of `way` is the dot's own. (Also back along it where that
        // is not the center's: the reach of a spot whose cone is narrow.)
        let its = |u: &Under| {
            let out = things[u.thing].out(u.dot)? * proj.world_per_px(u.at, 20.0);
            let goes = proj.project(u.at + out)? - u.px;
            let its = goes.normalized().dot(way.normalized());
            let back = center.is_none() && its < 0.0;
            Some(if back { its * -0.99 } else { its })
        };
        for (i, u) in all.iter().enumerate() {
            if let Some(its) = its(u).filter(|v| *v > best) {
                (best, meant) = (its, i);
            }
        }
    }
    let mut meant = all.swap_remove(meant);
    meant.shared = shared;
    Some(meant)
}

/// The path whose line is under the mouse, the nearest, and the place on it.
fn line_under(things: &[Thing], proj: &Proj, mouse: Pos2) -> Option<(usize, OnLine)> {
    let on = |(i, t): (usize, &Thing)| match &t.kind {
        Kind::Path { points, .. } => Some((i, points.under(proj, mouse)?)),
        _ => None,
    };
    let all = things.iter().enumerate().filter_map(on);
    all.min_by(|a, b| a.1.px.total_cmp(&b.1.px))
}

/// Where the mouse's ray meets the ball around `at`, on its near side or its
/// far one; where it is the nearest to the ball when it passes it by.
fn on_ball(proj: &Proj, mouse: Pos2, at: Vec3, far: f32, front: bool) -> Vec3 {
    let (eye, d) = proj.ray(mouse);
    let near = eye + d * (at - eye).dot(d);
    let off = near - at;
    let deep = (far * far - off.dot(off)).max(0.0).sqrt();
    near + d * if front { -deep } else { deep }
}

/// The point of an arc (`at` an angle) that is the nearest to the mouse on
/// the screen, going there from the angle `from`: seen edge on, an arc has two
/// that are as near.
fn on_arc(proj: &Proj, mouse: Pos2, at: impl Fn(f32) -> Vec3, from: f32) -> Vec3 {
    let far = |a: f32| {
        let p = proj.project(at(a)).filter(|_| (-PI..=PI).contains(&a));
        p.map_or(f32::MAX, |p| (p - mouse).length())
    };
    let (mut best, mut step) = ((far(from), from), 0.05);
    while step > 1e-5 {
        let [a, b] = [best.1 + step, best.1 - step].map(|a| (far(a), a));
        let next = if b.0 < a.0 { b } else { a };
        if next.0 < best.0 {
            best = next;
        } else {
            step *= 0.5;
        }
    }
    at(best.1)
}

enum Grab {
    Point(PointDrag),
    /// Along the arc a cone opens on: from the mouse to the dot.
    Arc(Vec2),
    /// Over a ball: from the mouse to the dot, and the side it is on.
    Ball {
        shift: Vec2,
        front: bool,
    },
}

/// A dot held.
pub struct Hold {
    /// The scene's file, the entity and its name: a path is only a place.
    file: PathBuf,
    path: Vec<usize>,
    name: Option<String>,
    /// Where it is, which a dot does not change: the way the dot goes is
    /// from there.
    frame: Option<Mat34>,
    /// What the file had.
    was: Thing,
    /// What the drag goes from: that, or with the point it put in.
    from: Thing,
    now: Thing,
    dot: Dot,
    grab: Grab,
    start: Pos2,
    /// Which of several dots at one place it is has not been said yet.
    unsaid: bool,
    /// Everything it can land on, once it asked.
    targets: Option<Targets>,
    mark: Option<Vec3>,
}

impl Hold {
    /// Take the dot `dot` of `thing`, which is at `at`, with the button that
    /// went down at `mouse`.
    fn begin(
        proj: &Proj,
        input: &ViewInput,
        thing: &Thing,
        (dot, at): (Dot, Vec3),
        mouse: Pos2,
    ) -> Option<Hold> {
        let path = input.selected.unwrap_or_default();
        let grab = match &thing.kind {
            Kind::Sun { about, .. } => Grab::Ball {
                shift: proj.project(at)? - mouse,
                front: (at - *about).dot(proj.forward()) <= 0.0,
            },
            Kind::Light { .. } if matches!(dot, Dot::Cone { .. }) => {
                Grab::Arc(proj.project(at)? - mouse)
            }
            _ => Grab::Point(PointDrag::begin(
                proj,
                mouse,
                at,
                thing.along(dot, at, proj),
            )?),
        };
        Some(Hold {
            file: input.scene_path.to_path_buf(),
            path: path.to_vec(),
            name: input.scene.get(path).map(|e| e.name.clone()),
            frame: ops::world_matrix(input.scene, path),
            was: thing.clone(),
            from: thing.clone(),
            now: thing.clone(),
            dot,
            grab,
            start: mouse,
            unsaid: false,
            targets: None,
            mark: None,
        })
    }

    /// Is the scene as the drag left it, with the same entity selected?
    fn holds(&self, input: &ViewInput, things: &[Thing]) -> bool {
        let path = input.selected.unwrap_or_default();
        let name = input.scene.get(path).map(|e| &e.name);
        self.file == input.scene_path
            && self.path == path
            && self.name.as_ref() == name
            && self.frame == ops::world_matrix(input.scene, path)
            && things
                .iter()
                .any(|t| t.same(&self.now) && t.says(&self.now))
    }

    /// Take the dot where the mouse is, or exactly to `land`.
    fn update(&mut self, proj: &Proj, mouse: Pos2, land: Option<Vec3>, held: &Held) {
        self.mark = land;
        let to = match (&self.grab, land) {
            (_, Some(at)) => Some(at),
            // (Back where it began: the file's bits.)
            _ if mouse == self.start => {
                self.now = self.from.clone();
                return;
            }
            (Grab::Point(p), None) => p.to(proj, mouse),
            (Grab::Arc(shift), None) => match (&self.was.kind, self.dot) {
                (Kind::Light { lit, .. }, Dot::Cone { outer, side }) => {
                    let LightKind::Spot {
                        dir,
                        inner: i,
                        outer: o,
                    } = lit.kind
                    else {
                        return;
                    };
                    let at = |a: f32| lit.pos + (dir * a.cos() + side * a.sin()) * lit.radius;
                    let from = if outer { o } else { i };
                    Some(on_arc(proj, mouse + *shift, at, from))
                }
                _ => None,
            },
            (Grab::Ball { shift, front }, None) => match self.was.kind {
                Kind::Sun { about, far, .. } => {
                    Some(on_ball(proj, mouse + *shift, about, far, *front))
                }
                _ => None,
            },
        };
        // Past the horizon it stays where it last was.
        let Some(to) = to else { return };
        // (Where it lands on something takes no steps.)
        let snap = if land.is_some() {
            Snap::default()
        } else {
            held.snap
        };
        self.now = self.from.dragged(self.dot, to, &snap, held.both);
    }

    fn edit(&self) -> Edit {
        Edit {
            path: self.path.clone(),
            place: self.was.place,
            value: self.now.value(self.dot),
        }
    }
}

/// The mouse, as the view has it this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mouse {
    /// Where the button went down, while it is.
    pub press: Option<Pos2>,
    pub over: Option<Pos2>,
    /// Where it is, over the view or not.
    pub at: Option<Pos2>,
    /// A drag begins in this frame.
    pub starts: bool,
    pub down: bool,
    /// The button went up where it went down.
    pub clicked: bool,
    /// On a path's line it puts in a point (Shift), on a point a click takes
    /// it out (Ctrl).
    pub adds: bool,
    pub removes: bool,
    /// Delete went down.
    pub delete: bool,
}

/// What the tool shows this frame.
#[derive(Default)]
pub struct Shown {
    things: Vec<Thing>,
    /// The dot that a press takes, or the one held.
    hot: Option<(usize, Dot)>,
    on: bool,
    /// The point that a press puts in: of which path, which of its points
    /// and where.
    new: Option<(usize, Dot, Vec3)>,
    /// A click takes the hot one out.
    goes: bool,
    /// A point was taken out, by Delete or by a click.
    deleted: bool,
}

impl Shown {
    /// Was a point taken out? A Delete here and now is not for the entity.
    pub fn deleted(&self) -> bool {
        self.deleted
    }

    /// Is the mouse on a dot, one that goes nowhere too?
    pub fn on(&self) -> bool {
        self.on
    }
}

impl Tools {
    /// One frame of the Shape tool: the dots there are, and what a drag on
    /// one changes, or a point put in or taken out. `about` is what the view
    /// looks at.
    pub fn shape(
        &mut self,
        proj: &Proj,
        input: &ViewInput,
        about: Vec3,
        mouse: &Mouse,
        held: &Held,
    ) -> (Shown, Option<Edit>) {
        let mut shown = Shown {
            things: things(input, proj, about),
            ..Shown::default()
        };
        self.work.dotted += shown.things.len();
        if self
            .hold
            .as_ref()
            .is_some_and(|h| !h.holds(input, &shown.things))
        {
            self.end_dot();
        }
        // (A button held a while before the mouse goes: the way it goes says
        // then which dot is meant.)
        let gone = |from: Pos2| mouse.at.map_or(Vec2::ZERO, |at| at - from);
        let said = |from: Pos2| gone(from).length() >= SAID_PX;
        let again = self.hold.as_ref().filter(|h| h.unsaid && said(h.start));
        let again = again.map(|h| h.start);
        if again.is_some() {
            self.hold = None;
        }
        // Ctrl + click and Delete are for the path's point that the mouse is
        // on, whatever other dot is there or held: never for the entity.
        let point = |at: Pos2| under(&shown.things, proj, at, Vec2::ZERO, true);
        let out = mouse.over.filter(|at| mouse.delete && point(*at).is_some());
        let held_point = |h: &Hold| matches!(h.dot, Dot::At(_));
        if out.is_some() && self.hold.as_ref().is_some_and(|h| !held_point(h)) {
            self.end_dot();
        }
        let mut done = None;
        if self.hold.is_none()
            && let Some(at) = out.or(again).or(mouse.press).or(mouse.over)
        {
            let way = again.or(mouse.press).map_or(Vec2::ZERO, gone);
            // (A drag with Ctrl is a drag, of the dot it began on.)
            let drags = again.is_some() || mouse.starts;
            let first = mouse.delete || (mouse.removes && !drags);
            let u = first.then(|| point(at)).flatten();
            let u = u.or_else(|| under(&shown.things, proj, at, way, false));
            shown.on = u.is_some();
            if let Some(u) = u.filter(|u| u.goes) {
                shown.hot = Some((u.thing, u.dot));
                if again.is_some() || (mouse.starts && mouse.press.is_some()) {
                    let thing = &shown.things[u.thing];
                    self.hold = Hold::begin(proj, input, thing, (u.dot, u.at), at);
                    if let Some(h) = &mut self.hold {
                        h.unsaid = u.shared && !said(at);
                    }
                }
            } else if !shown.on
                && mouse.adds
                && let Some((i, on)) = line_under(&shown.things, proj, at)
                && let Some((with, dot)) = shown.things[i].with(&on, &held.snap)
                && let Some((_, new)) = with.dots().into_iter().find(|d| d.0 == dot)
            {
                shown.on = true;
                if mouse.starts && mouse.press.is_some() {
                    let hold = Hold::begin(proj, input, &with, (dot, new), at);
                    self.hold = hold.map(|h| Hold {
                        was: shown.things[i].clone(),
                        ..h
                    });
                } else if mouse.clicked {
                    done = Some((i, with));
                } else {
                    shown.new = Some((i, dot, new));
                }
            }
        }
        let mut edit = match mouse.at {
            Some(at) => self.held_dot(proj, input, at, held),
            None => None,
        };
        if let Some(h) = &self.hold {
            // (As the drag has it: the scene has it from the next frame on.)
            if let Some(i) = shown.things.iter().position(|t| t.same(&h.was)) {
                shown.things[i] = h.now.clone();
                shown.hot = Some((i, h.dot));
                shown.on = true;
            }
        }
        if let Some((i, dot @ Dot::At(_))) = shown.hot {
            shown.goes = mouse.removes && self.hold.is_none();
            if mouse.delete || (shown.goes && mouse.clicked) {
                // (One held is let go: its drag and this are one edit.)
                self.end_dot();
                done = shown.things[i].without(dot).map(|t| (i, t));
                (shown.hot, shown.deleted) = (None, true);
            }
        }
        if let Some((i, now)) = done {
            edit = Some(Edit {
                path: input.selected.unwrap_or_default().to_vec(),
                place: now.place,
                value: now.value(Dot::At(0)),
            });
            shown.things[i] = now;
        }
        if !mouse.down {
            self.end_dot();
        }
        (shown, edit)
    }

    /// Take the dot held where the mouse is.
    fn held_dot(
        &mut self,
        proj: &Proj,
        input: &ViewInput,
        mouse: Pos2,
        held: &Held,
    ) -> Option<Edit> {
        let colliders = self.look == super::Look::Colliders;
        let through = self.look == super::Look::Wireframe;
        let Tools {
            hold, shapes, work, ..
        } = self;
        let h = hold.as_mut().filter(|h| !h.unsaid)?;
        let lands = matches!(h.dot, Dot::Of(_) | Dot::At(_) | Dot::Reach(_));
        let lands = lands && mouse != h.start;
        let land = if lands && (held.vertex || held.surface) {
            let project = input.project;
            let targets = h.targets.get_or_insert_with(|| {
                // (A collider is fitted to its own model, but does not land
                // on itself.)
                let own = [h.path.clone()];
                let but = if colliders { &own[..] } else { &[] };
                Targets::new(&input.resolved.items, project, but, colliders, work)
            });
            if held.vertex {
                targets.vertex(project, shapes, proj, mouse, through, work)
            } else {
                let hit = targets.surface(project, shapes, proj, mouse, work);
                hit.map(|h| h.at)
            }
        } else {
            None
        };
        h.update(proj, mouse, land, held);
        Some(h.edit())
    }

    /// End the drag of a dot and put its numbers back: the file's. Nothing
    /// where they are no longer the ones it left.
    pub fn cancel_shape(&mut self, proj: &Proj, input: &ViewInput, about: Vec3) -> Option<Edit> {
        let h = self.hold.as_ref()?;
        let was = Edit {
            value: h.was.value(h.dot),
            ..h.edit()
        };
        let holds = h.holds(input, &things(input, proj, about));
        self.end_dot();
        holds.then_some(was)
    }

    fn end_dot(&mut self) {
        if self.hold.is_some() {
            self.end();
        }
    }

    /// The Shape tool's dots, and the number the one held has.
    pub fn draw_shape(
        &self,
        painter: &egui::Painter,
        proj: &Proj,
        shown: &Shown,
        mouse: Option<Pos2>,
    ) {
        for (i, t) in shown.things.iter().enumerate() {
            let hot = shown.hot.filter(|(j, _)| *j == i).map(|(_, d)| d);
            t.draw(painter, proj, hot);
        }
        let Some(m) = mouse else { return };
        let say = |text: String| label(painter, m + Vec2::new(14.0, 10.0), text);
        // What a click does here, while the key for it is held.
        if let Some((i, dot, at)) = shown.new {
            let t = &shown.things[i];
            handle::draw_dot(painter, proj, at, t.color());
            say(format!("Add {}", t.point(dot)));
        }
        if let Some((i, dot)) = shown.hot.filter(|_| shown.goes) {
            let t = &shown.things[i];
            for (_, at) in t.dots().into_iter().filter(|d| d.0 == dot) {
                handle::draw_dot(painter, proj, at, c::ERROR);
            }
            say(format!("Delete {}", t.point(dot)));
        }
        let Some(h) = &self.hold else { return };
        say(h.now.text(h.dot));
        if let Some(at) = h.mark {
            targets::mark(painter, proj, at, None);
        }
    }
}

#[cfg(test)]
mod tests;
