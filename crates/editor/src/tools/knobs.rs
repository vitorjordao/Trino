//! The Shape tool (T; issue #331, ADR 0102): dots on what the selected
//! entity's numbers draw, its collider, its light and the props its schema
//! has a gizmo for, and on the sun when nothing is selected, where the
//! Inspector shows the scene. Dragging one writes the number the Inspector
//! shows.
//!
//! A dot is there for a number the file has: an instance's own values, not
//! its prefab's, and no center for a field without an offset. Nothing here
//! runs with another tool, or beyond the sun's one dot with no selection.

use std::collections::{BTreeMap, BTreeSet};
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
use super::snap::Snap;
use super::targets::{self, Targets};
use super::volume::{AXES, Form, Limits, Part, Volume, tidy};
use super::{Held, Tools, prop_gizmo, turn};
use crate::gizmo::Proj;
use crate::ops;
use crate::theme::c;
use crate::viewport::ViewInput;

/// The reach a light may have, and a spot's outer half-angle: the
/// Inspector's.
const REACH: (f32, f32) = (0.05, 1000.0);
const CONE: (f32, f32) = (1.0, 90.0);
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
fn items_of<'a>(items: &'a [DrawItem], path: &[usize]) -> &'a [DrawItem] {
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
            let kind = collider(def, item.matrix, item);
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
                volume.along(p, proj.forward())
            }
            (Dot::Reach(dir), _) => Along::Line(dir),
            (Dot::Cone { side, .. }, Kind::Light { lit, .. }) => {
                let LightKind::Spot { dir, .. } = lit.kind else {
                    return Along::Plane(proj.forward());
                };
                // On the plane that holds the cone's axis; seen edge on, the
                // way the edge opens.
                let plane = turn::unit(dir.cross(side));
                let view = turn::unit(at - proj.eye);
                if plane.dot(view).abs() > 0.25 {
                    return Along::Plane(plane);
                }
                let to = at - lit.pos;
                let opens = side * to.dot(dir) - dir * to.dot(side);
                Along::Line(turn::unit(opens))
            }
            _ => Along::Plane(proj.forward()),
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
            (Dot::Reach(dir), Kind::Light { def, lit }) => {
                let far = turn::dot(turn::between(lit.pos, to), turn::v3(dir));
                let far = tidy(f64::from(snap.length(far as f32)), 1.0);
                def.radius = far.max(REACH.0).min(REACH.1);
                lit.radius = def.radius;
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
                    let angle = to.dot(side).atan2(to.dot(*dir)).to_degrees();
                    let angle = tidy(f64::from(snap.angle(angle)), 100.0);
                    if outer {
                        *o = angle.max(CONE.0).min(CONE.1);
                        *i = i.min(*o);
                    } else {
                        *i = angle.max(0.0).min(*o);
                    }
                    (*lit_i, *lit_o) = (i.to_radians(), o.to_radians());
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
            Kind::Prop { color, .. } => *color,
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
            Kind::Prop { .. } | Kind::Light { .. } => {}
        }
        for (dot, at) in self.dots() {
            handle::draw_dot(painter, proj, at, color);
            if hot == Some(dot)
                && let Some(p) = proj.project(at)
            {
                painter.circle_filled(p, handle::DOT_PX - 1.0, Color32::WHITE);
            }
        }
    }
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

enum Grab {
    Point(PointDrag),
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
    was: Thing,
    now: Thing,
    dot: Dot,
    grab: Grab,
    start: Pos2,
    /// Everything it can land on, once it asked.
    targets: Option<Targets>,
    mark: Option<Vec3>,
}

impl Hold {
    fn begin(proj: &Proj, input: &ViewInput, thing: &Thing, dot: Dot, mouse: Pos2) -> Option<Hold> {
        let path = input.selected.unwrap_or_default();
        let (_, at) = thing.dots().into_iter().find(|(d, _)| *d == dot)?;
        let grab = match &thing.kind {
            Kind::Sun { about, .. } => Grab::Ball {
                shift: proj.project(at)? - mouse,
                front: (at - *about).dot(proj.forward()) <= 0.0,
            },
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
            now: thing.clone(),
            dot,
            grab,
            start: mouse,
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
                self.now = self.was.clone();
                return;
            }
            (Grab::Point(p), None) => p.to(proj, mouse),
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
        self.now = self.was.dragged(self.dot, to, &snap, held.both);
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
}

/// What the tool shows this frame.
#[derive(Default)]
pub struct Shown {
    things: Vec<Thing>,
    /// The dot under the mouse, or held.
    hot: Option<(usize, Dot)>,
}

impl Shown {
    /// Is the mouse on a dot?
    pub fn hot(&self) -> bool {
        self.hot.is_some()
    }
}

impl Tools {
    /// One frame of the Shape tool: the dots there are, and what a drag on
    /// one changes. `about` is what the view looks at.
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
            hot: None,
        };
        self.work.dotted += shown.things.len();
        if self
            .hold
            .as_ref()
            .is_some_and(|h| !h.holds(input, &shown.things))
        {
            self.end_dot();
        }
        if self.hold.is_none() {
            // The dot nearest to the mouse, or to where the button went down.
            let near = |at: Pos2| {
                let dots = shown.things.iter().enumerate();
                dots.flat_map(|(i, t)| t.dots().into_iter().map(move |(d, p)| (i, d, p)))
                    .filter(|(_, _, p)| handle::over_dot(proj, *p, at))
                    .filter_map(|(i, d, p)| Some(((proj.project(p)? - at).length(), i, d)))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, i, d)| (i, d))
            };
            shown.hot = mouse.press.or(mouse.over).and_then(near);
            if let (Some((i, dot)), Some(at), true) = (shown.hot, mouse.press, mouse.starts) {
                self.hold = Hold::begin(proj, input, &shown.things[i], dot, at);
            }
        }
        let edit = match mouse.at {
            Some(at) => self.held_dot(proj, input, at, held),
            None => None,
        };
        if let Some(h) = &self.hold {
            // (As the drag has it: the scene has it from the next frame on.)
            if let Some(i) = shown.things.iter().position(|t| t.same(&h.was)) {
                shown.things[i] = h.now.clone();
                shown.hot = Some((i, h.dot));
            }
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
        let h = hold.as_mut()?;
        let lands = matches!(h.dot, Dot::Of(_) | Dot::Reach(_)) && mouse != h.start;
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

    /// End the drag of a dot and put its numbers back: the file's.
    pub fn cancel_shape(&mut self) -> Option<Edit> {
        let h = self.hold.as_ref()?;
        let was = Edit {
            value: h.was.value(h.dot),
            ..h.edit()
        };
        self.end_dot();
        Some(was)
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
        let (Some(h), Some(m)) = (&self.hold, mouse) else {
            return;
        };
        label(painter, m + Vec2::new(14.0, 10.0), h.now.text(h.dot));
        if let Some(at) = h.mark {
            targets::mark(painter, proj, at, None);
        }
    }
}

#[cfg(test)]
mod tests;
