//! The fields of what the Inspector edits, one by one (issue #330, ADR 0109):
//! where two values differ, and what an edit of one gives the others.
//!
//! Every component is listed here by [`fields!`], which takes it apart whole:
//! a field added to one of them does not compile until it is listed, so an
//! edit of several entities cannot forget it.

use std::collections::BTreeMap;
use std::mem::discriminant;

use trino_scene::curve::KeyDef;
use trino_scene::{
    AnimComponent, AnimGraphComponent, BlockOverride, BlockRef, CharacterComponent,
    ColliderComponent, ColliderOverride, CurveProp, GlowComponent, GlowModeDef, LampShadowDef,
    LightComponent, LightKindDef, LodAt, LodDef, LodPlatforms, ModelComponent, OutlineComponent,
    Override, PlatformVariants, PrefabInstance, PropField, PropValue, RampDirDef, ShadowCastDef,
    ShadowComponent, ShapeDef, SlotColorDef, SoundComponent, SpriteComponent, Target, Transform,
    TransformOverride, Variant, VisComponent,
};

/// Where a field is: its path (`light.radius`, `transform.pos.0`) as a
/// number, so that looking at a field of a thousand entities writes no text.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct At(u64);

impl At {
    pub const ENTITY: At = At(0xcbf2_9ce4_8422_2325);

    /// From an entity: `At::of("light.radius")`.
    pub fn of(path: &str) -> At {
        path.split('.').fold(At::ENTITY, At::field)
    }

    /// The field `name` of what is here.
    pub fn field(self, name: &str) -> At {
        // (FNV-1a, a byte that no name has between two.)
        let add = |h: u64, b: u8| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        At(add(name.bytes().fold(self.0, add), 0xff))
    }

    /// The `i`th of the list that is here.
    pub fn index(self, i: usize) -> At {
        let digit = |at: At, d: usize| At((at.0 ^ d as u64).wrapping_mul(0x0100_0000_01b3));
        let mut at = At(self.0 ^ 0x5bd1_e995);
        let mut left = i;
        loop {
            at = digit(at, left % 256);
            left /= 256;
            if left == 0 {
                return at.field("");
            }
        }
    }

    /// Whether what may be there (a component, a value of an instance's own)
    /// is: a field beside those it has.
    pub fn has(self) -> At {
        self.field("has")
    }

    /// Which of its variants an enumeration with fields is.
    pub fn kind(self) -> At {
        self.field("is")
    }
}

/// Something edited field by field.
pub trait Fields: Clone + PartialEq {
    /// Give `to` what an edit changed: the fields where `was` (the value
    /// edited, before) and `now` (after) differ, and the ones in `said`,
    /// differ or not. What `to` has no place for is left out.
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]);

    /// Every field where `a` and `b` differ, after those inside it. Do they?
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool;
}

/// What is one value: written whole.
macro_rules! whole {
    ($($ty:ty),* $(,)?) => {$(
        impl Fields for $ty {
            fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
                if was != now || said.contains(&at) {
                    to.clone_from(now);
                }
            }
            fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
                let differ = a != b;
                if differ {
                    out(at);
                }
                differ
            }
        }
    )*};
}

whole! {
    bool, u8, i32, String, [u8; 3], [u8; 4], BlockRef,
    // (A choice of one, or of none.)
    Option<String>, Option<bool>, Option<LodAt>, Option<[u8; 4]>,
    GlowModeDef, RampDirDef, ShadowCastDef,
    trino_scene::curve::TangentDef, trino_scene::curve::WrapDef,
}

impl Fields for f32 {
    fn write(was: &f32, now: &f32, to: &mut f32, at: At, said: &[At]) {
        if !same(*was, *now) || said.contains(&at) {
            *to = *now;
        }
    }
    fn differ(a: &f32, b: &f32, at: At, out: &mut dyn FnMut(At)) -> bool {
        let differ = !same(*a, *b);
        if differ {
            out(at);
        }
        differ
    }
}

/// (A NaN of a file somebody broke is the NaN it is: no edit.)
fn same(a: f32, b: f32) -> bool {
    a == b || a.to_bits() == b.to_bits()
}

/// A structure, by its fields: all of them, or it does not compile.
macro_rules! fields {
    ($($ty:ident { $($name:ident),* $(,)? })*) => {$(
        impl Fields for $ty {
            fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
                if said.contains(&at) {
                    return to.clone_from(now);
                }
                let $ty { $($name),* } = now;
                $(Fields::write(&was.$name, $name, &mut to.$name, at.field(stringify!($name)), said);)*
            }
            fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
                let $ty { $($name),* } = a;
                let mut any = false;
                $(any |= Fields::differ($name, &b.$name, at.field(stringify!($name)), out);)*
                if any {
                    out(at);
                }
                any
            }
        }
    )*};
}

fields! {
    SpriteComponent { path, flip_x, flip_y, tint }
    ShadowComponent { cast, radius, receive, unshadowed }
    CharacterComponent { height, radius, max_slope_deg, step_height }
    OutlineComponent { color, radius, pixels }
    GlowComponent { radius, color, sprite, mode }
    SoundComponent { path, radius, volume }
    LightComponent { kind, color, intensity, radius, shadow }
    LampShadowDef { strength, bias, softness, near }
    ColliderComponent { shape, offset, trigger, layer, one_way }
    LodDef { distance, path, impostor, platforms }
    LodPlatforms { pc, n64, n3ds, web, n64_expanded, n3ds_new }
    Variant { model, material, scale, visible, disabled }
    CurveProp { pre, post, keys }
    KeyDef { time, value, in_tangent, out }
}

impl<const N: usize> Fields for [f32; N] {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if said.contains(&at) {
            *to = *now;
        }
        for i in 0..N {
            f32::write(&was[i], &now[i], &mut to[i], at.index(i), said);
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let mut any = false;
        for i in 0..N {
            any |= f32::differ(&a[i], &b[i], at.index(i), out);
        }
        if any {
            out(at);
        }
        any
    }
}

/// What an entity, or an instance, may have or not. Having it is a field of
/// its own ([`At::has`]): one that gets it leaves those that have one as they
/// are, one that loses it takes it from all, and an edit of what is in it goes
/// to those that have it.
pub trait Part: Fields {}

impl Part for SpriteComponent {}
impl Part for ShadowComponent {}
impl Part for CharacterComponent {}
impl Part for OutlineComponent {}
impl Part for GlowComponent {}
impl Part for SoundComponent {}
impl Part for LightComponent {}
impl Part for LampShadowDef {}
impl Part for ColliderComponent {}
impl Part for ModelComponent {}
impl Part for VisComponent {}
impl Part for AnimGraphComponent {}
impl Part for PrefabInstance {}
impl Part for [f32; 3] {}

impl<T: Part> Fields for Option<T> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if said.contains(&at) {
            return to.clone_from(now);
        }
        let had = to.is_some();
        if had != now.is_some() && (was.is_some() != now.is_some() || said.contains(&at.has())) {
            to.clone_from(now);
        } else if let (Some(now), Some(to)) = (now, to) {
            T::write(was.as_ref().unwrap_or(now), now, to, at, said);
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => T::differ(a, b, at, out),
            (None, None) => false,
            _ => {
                out(at.has());
                true
            }
        }
    }
}

/// A list. One element that changed is a change of the same place in the
/// others' lists, where they have it; another length or order is a new list,
/// for all.
impl<T: Fields> Fields for Vec<T> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        let changed = was.iter().zip(now).filter(|(a, b)| a != b).count();
        if said.contains(&at) || was.len() != now.len() || changed > 1 {
            return to.clone_from(now);
        }
        for (i, to) in to.iter_mut().enumerate().take(now.len()) {
            T::write(&was[i], &now[i], to, at.index(i), said);
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let mut any = a.len() != b.len();
        for (i, a) in a.iter().enumerate() {
            any |= match b.get(i) {
                Some(b) => T::differ(a, b, at.index(i), out),
                None => {
                    out(at.index(i));
                    true
                }
            };
        }
        if any {
            out(at);
        }
        any
    }
}

/// Things of a list told apart by a name: each is its own, wherever it is.
struct Named<'a, T> {
    same: &'a dyn Fn(&T, &T) -> bool,
    at: &'a dyn Fn(&T) -> At,
}

impl<T: Clone + PartialEq> Named<'_, T> {
    fn find<'l>(&self, list: &'l [T], one: &T) -> Option<&'l T> {
        list.iter().find(|x| (self.same)(x, one))
    }

    /// One that came goes to those without, one that went goes from all, and
    /// `each` writes one that is in the three.
    fn write(
        &self,
        [was, now]: [&[T]; 2],
        to: &mut Vec<T>,
        said: &[At],
        each: &dyn Fn(&T, &T, &mut T),
    ) {
        for w in was.iter().filter(|w| self.find(now, w).is_none()) {
            to.retain(|t| !(self.same)(t, w));
        }
        for n in now {
            let at = (self.at)(n);
            let place = to.iter().position(|t| (self.same)(t, n));
            match (self.find(was, n), place) {
                (None, None) => to.push(n.clone()),
                (_, None) if said.contains(&at) || said.contains(&at.has()) => to.push(n.clone()),
                (_, Some(i)) if said.contains(&at) => to[i] = n.clone(),
                (was, Some(i)) => each(was.unwrap_or(n), n, &mut to[i]),
                (Some(_), None) => {}
            }
        }
    }

    fn differ(
        &self,
        a: &[T],
        b: &[T],
        out: &mut dyn FnMut(At),
        each: &dyn Fn(&T, &T, At, &mut dyn FnMut(At)) -> bool,
    ) -> bool {
        let mut any = false;
        for x in a {
            let at = (self.at)(x);
            any |= match self.find(b, x) {
                Some(y) => each(x, y, at, out),
                None => {
                    out(at.has());
                    true
                }
            };
        }
        any | b.iter().any(|y| self.find(a, y).is_none())
    }
}

/// The fields of a block, of a structure or of an override, by their key.
impl Fields for Vec<PropField> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if said.contains(&at) {
            return to.clone_from(now);
        }
        let named = Named {
            same: &|a: &PropField, b| a.key == b.key,
            at: &|f| at.field(&f.key),
        };
        named.write([was, now], to, said, &|w, n, t| {
            PropValue::write(&w.value, &n.value, &mut t.value, at.field(&n.key), said);
        });
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let named = Named {
            same: &|a: &PropField, b| a.key == b.key,
            at: &|f| at.field(&f.key),
        };
        let any = named.differ(a, b, out, &|a, b, at, out| {
            PropValue::differ(&a.value, &b.value, at, out)
        });
        if any {
            out(at);
        }
        any
    }
}

impl Fields for PropValue {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        macro_rules! by_type {
            ($($ty:ident)*) => {
                match (was, now, &mut *to) {
                    (PropValue::Flags(was), PropValue::Flags(now), PropValue::Flags(to)) => {
                        write_set(was, now, to, at, said)
                    }
                    $((PropValue::$ty(was), PropValue::$ty(now), PropValue::$ty(to)) => {
                        Fields::write(was, now, to, at, said)
                    })*
                    // Of another type: the one edited got its own back, or
                    // somebody wants this one everywhere.
                    _ => {
                        if was.ty() != now.ty() && to.ty() != now.ty() || said.contains(&at) {
                            to.clone_from(now);
                        }
                    }
                }
            };
        }
        by_type! {
            I32 F32 Bool Text Vec2 Vec3 Color Asset Entity Enum Struct Block Curve
            I32s F32s Bools Texts Vec2s Vec3s Colors Assets Entities Enums Structs Blocks
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        macro_rules! by_type {
            ($($ty:ident)*) => {
                match (a, b) {
                    (PropValue::Flags(a), PropValue::Flags(b)) => differ_set(a, b, at, out),
                    $((PropValue::$ty(a), PropValue::$ty(b)) => Fields::differ(a, b, at, out),)*
                    _ => {
                        out(at);
                        true
                    }
                }
            };
        }
        by_type! {
            I32 F32 Bool Text Vec2 Vec3 Color Asset Entity Enum Struct Block Curve
            I32s F32s Bools Texts Vec2s Vec3s Colors Assets Entities Enums Structs Blocks
        }
    }
}

/// Names that are there or not, in any order (tags, flags, groups): one that
/// came goes to those without it, one that went goes from all.
pub fn write_set(was: &[String], now: &[String], to: &mut Vec<String>, at: At, said: &[At]) {
    if said.contains(&at) {
        return *to = now.to_vec();
    }
    to.retain(|x| now.contains(x) || !(was.contains(x) || said.contains(&at.field(x))));
    let came = |x: &&String| !was.contains(x) || said.contains(&at.field(x));
    let new: Vec<_> = now.iter().filter(came).cloned().collect();
    for x in new {
        if !to.contains(&x) {
            to.push(x);
        }
    }
    // (In the order the one edited has them.)
    to.sort_by_key(|x| now.iter().position(|n| n == x).unwrap_or(usize::MAX));
}

pub fn differ_set(a: &[String], b: &[String], at: At, out: &mut dyn FnMut(At)) -> bool {
    let mut any = false;
    let only_a = a.iter().filter(|x| !b.contains(x));
    for x in only_a.chain(b.iter().filter(|x| !a.contains(x))) {
        out(at.field(x));
        any = true;
    }
    if any {
        out(at);
    }
    any
}

/// Which variant an enumeration with fields is, when that was chosen: those
/// that are that one already keep their numbers.
fn choose<T: Clone>(was: &T, now: &T, to: &mut T, at: At, said: &[At]) {
    let chosen = discriminant(was) != discriminant(now) || said.contains(&at.kind());
    if said.contains(&at) || chosen && discriminant(to) != discriminant(now) {
        to.clone_from(now);
    }
}

impl Fields for LightKindDef {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        use LightKindDef::Spot;
        choose(was, now, to, at, said);
        if let (Spot { inner: a, outer: b }, Spot { inner: c, outer: d }, Spot { inner, outer }) =
            (was, now, to)
        {
            f32::write(a, c, inner, at.field("inner"), said);
            f32::write(b, d, outer, at.field("outer"), said);
            // (As the Inspector holds the one it shows.)
            if !same(*b, *d) || said.contains(&at.field("outer")) {
                *inner = inner.min(*outer);
            }
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        use LightKindDef::{Point, Spot};
        match (a, b) {
            (Point, Point) => false,
            (Spot { inner: a, outer: b }, Spot { inner: c, outer: d }) => {
                f32::differ(a, c, at.field("inner"), out)
                    | f32::differ(b, d, at.field("outer"), out)
            }
            _ => {
                out(at.kind());
                true
            }
        }
    }
}

impl Fields for ShapeDef {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        use ShapeDef::*;
        choose(was, now, to, at, said);
        match (was, now, to) {
            (Box { size: a }, Box { size: b }, Box { size }) => {
                Fields::write(a, b, size, at.field("size"), said);
            }
            (Sphere { radius: a }, Sphere { radius: b }, Sphere { radius }) => {
                f32::write(a, b, radius, at.field("radius"), said);
            }
            (
                Capsule {
                    radius: a,
                    height: b,
                },
                Capsule {
                    radius: c,
                    height: d,
                },
                Capsule { radius, height },
            ) => {
                f32::write(a, c, radius, at.field("radius"), said);
                f32::write(b, d, height, at.field("height"), said);
            }
            (Ramp { size: a, dir: b }, Ramp { size: c, dir: d }, Ramp { size, dir }) => {
                Fields::write(a, c, size, at.field("size"), said);
                Fields::write(b, d, dir, at.field("dir"), said);
            }
            (Mesh(a), Mesh(b), Mesh(to)) => Fields::write(a, b, to, at.field("mesh"), said),
            // Another shape: these numbers are not of it.
            _ => {}
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        use ShapeDef::*;
        match (a, b) {
            (Auto, Auto) => false,
            (Box { size: a }, Box { size: b }) => Fields::differ(a, b, at.field("size"), out),
            (Sphere { radius: a }, Sphere { radius: b }) => {
                f32::differ(a, b, at.field("radius"), out)
            }
            (
                Capsule {
                    radius: a,
                    height: b,
                },
                Capsule {
                    radius: c,
                    height: d,
                },
            ) => {
                f32::differ(a, c, at.field("radius"), out)
                    | f32::differ(b, d, at.field("height"), out)
            }
            (Ramp { size: a, dir: b }, Ramp { size: c, dir: d }) => {
                Fields::differ(a, c, at.field("size"), out)
                    | Fields::differ(b, d, at.field("dir"), out)
            }
            (Mesh(a), Mesh(b)) => Fields::differ(a, b, at.field("mesh"), out),
            _ => {
                out(at.kind());
                true
            }
        }
    }
}

impl Fields for VisComponent {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        use VisComponent::*;
        choose(was, now, to, at, said);
        match (was, now, to) {
            (Cell { size: a, groups: b }, Cell { size: c, groups: d }, Cell { size, groups }) => {
                Fields::write(a, c, size, at.field("size"), said);
                write_set(b, d, groups, at.field("groups"), said);
            }
            (
                Portal { size: s, a, b },
                Portal {
                    size: t,
                    a: c,
                    b: d,
                },
                to,
            ) => {
                let Portal { size, a: e, b: f } = to else {
                    return;
                };
                Fields::write(s, t, size, at.field("size"), said);
                Fields::write(a, c, e, at.field("a"), said);
                Fields::write(b, d, f, at.field("b"), said);
            }
            _ => {}
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        use VisComponent::*;
        match (a, b) {
            (Cell { size: a, groups: b }, Cell { size: c, groups: d }) => {
                Fields::differ(a, c, at.field("size"), out)
                    | differ_set(b, d, at.field("groups"), out)
            }
            (
                Portal { size: s, a, b },
                Portal {
                    size: t,
                    a: c,
                    b: d,
                },
            ) => {
                Fields::differ(s, t, at.field("size"), out)
                    | Fields::differ(a, c, at.field("a"), out)
                    | Fields::differ(b, d, at.field("b"), out)
            }
            _ => {
                out(at.kind());
                true
            }
        }
    }
}

/// The clip is a choice of one or of none; its speed is of those that play.
impl Fields for Option<AnimComponent> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        let clip = |a: &Option<AnimComponent>| a.as_ref().map(|a| a.clip.clone());
        let clip_at = at.field("clip");
        if clip(was) != clip(now) || said.contains(&at) || said.contains(&clip_at) {
            match (now, &mut *to) {
                (Some(now), Some(to)) => to.clip.clone_from(&now.clip),
                _ => to.clone_from(now),
            }
        }
        if let (Some(now), Some(to)) = (now, to) {
            let was = was.as_ref().map_or(now.speed, |a| a.speed);
            f32::write(&was, &now.speed, &mut to.speed, at.field("speed"), said);
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        match (a, b) {
            (None, None) => false,
            (Some(a), Some(b)) => {
                let AnimComponent { clip, speed } = a;
                Fields::differ(clip, &b.clip, at.field("clip"), out)
                    | f32::differ(speed, &b.speed, at.field("speed"), out)
            }
            _ => {
                out(at.field("clip"));
                true
            }
        }
    }
}

/// What a model has for its own parts (its clip, its lighter meshes, a
/// material per submesh) goes to the entities with the same model.
impl Fields for ModelComponent {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if said.contains(&at) {
            return to.clone_from(now);
        }
        let ModelComponent {
            path,
            material,
            tint,
            anim,
            lod,
            palette,
            materials,
        } = now;
        let another = was.path != *path;
        if (another || said.contains(&at.field("path"))) && to.path != *path {
            // (The clip was the other mesh's: the one that came with this.)
            to.path.clone_from(path);
            to.anim = anim.clone().filter(|_| another);
        }
        Fields::write(
            &was.material,
            material,
            &mut to.material,
            at.field("material"),
            said,
        );
        Fields::write(&was.tint, tint, &mut to.tint, at.field("tint"), said);
        let mut slots: Vec<u8> = (1..=4).collect();
        slots.extend(was.palette.iter().chain(palette).map(|d| d.slot));
        for slot in slots {
            let of = |list: &[SlotColorDef]| list.iter().find(|d| d.slot == slot).cloned();
            let (was, now) = (of(&was.palette), of(palette));
            if was != now || said.contains(&at.field("palette").index(slot.into())) {
                to.palette.retain(|d| d.slot != slot);
                to.palette.extend(now);
                to.palette.sort_by_key(|d| d.slot);
            }
        }
        if to.path != *path {
            return;
        }
        if !another {
            Fields::write(&was.anim, anim, &mut to.anim, at.field("anim"), said);
        }
        Fields::write(&was.lod, lod, &mut to.lod, at.field("lod"), said);
        let at = at.field("materials");
        let of = |list: &[String], i: usize| list.get(i).cloned().unwrap_or_default();
        if was.materials != *materials && materials.is_empty() || said.contains(&at) {
            to.materials.clone_from(materials);
        }
        for i in 0..materials.len() {
            if of(&was.materials, i) != materials[i] || said.contains(&at.index(i)) {
                to.materials
                    .resize(materials.len().max(to.materials.len()), String::new());
                to.materials[i].clone_from(&materials[i]);
            }
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let ModelComponent {
            path,
            material,
            tint,
            anim,
            lod,
            palette,
            materials,
        } = a;
        let mut any = Fields::differ(path, &b.path, at.field("path"), out)
            | Fields::differ(material, &b.material, at.field("material"), out)
            | Fields::differ(tint, &b.tint, at.field("tint"), out)
            | Fields::differ(anim, &b.anim, at.field("anim"), out)
            | Fields::differ(lod, &b.lod, at.field("lod"), out);
        if *palette != b.palette {
            out(at.field("palette"));
            let of = |list: &[SlotColorDef], slot| list.iter().find(|d| d.slot == slot).cloned();
            for slot in palette.iter().chain(&b.palette).map(|d| d.slot) {
                if of(palette, slot) != of(&b.palette, slot) {
                    out(at.field("palette").index(slot.into()));
                    any = true;
                }
            }
        }
        let mut other = false;
        for i in 0..materials.len().max(b.materials.len()) {
            let of = |list: &[String]| list.get(i).cloned().unwrap_or_default();
            if of(materials) != of(&b.materials) {
                out(at.field("materials").index(i));
                other = true;
            }
        }
        if other {
            out(at.field("materials"));
            any = true;
        }
        if any {
            out(at);
        }
        any
    }
}

/// A state and the parameters are of a graph: they go to the entities with it.
impl Fields for AnimGraphComponent {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        let AnimGraphComponent {
            graph,
            state,
            params,
            root_motion,
        } = now;
        Fields::write(
            &was.root_motion,
            root_motion,
            &mut to.root_motion,
            at.field("root_motion"),
            said,
        );
        let another = was.graph != *graph;
        if (another || said.contains(&at.field("graph"))) && to.graph != *graph {
            // (The state and the numbers were the other graph's.)
            to.graph.clone_from(graph);
            to.state = state.clone().filter(|_| another);
            to.params.clear();
            if another {
                to.params.clone_from(params);
            }
        }
        if !another && to.graph == *graph {
            Fields::write(&was.state, state, &mut to.state, at.field("state"), said);
            Fields::write(
                &was.params,
                params,
                &mut to.params,
                at.field("params"),
                said,
            );
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let AnimGraphComponent {
            graph,
            state,
            params,
            root_motion,
        } = a;
        let any = Fields::differ(graph, &b.graph, at.field("graph"), out)
            | Fields::differ(state, &b.state, at.field("state"), out)
            | Fields::differ(params, &b.params, at.field("params"), out)
            | Fields::differ(root_motion, &b.root_motion, at.field("root_motion"), out);
        if any {
            out(at);
        }
        any
    }
}

impl Fields for BTreeMap<String, f32> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if said.contains(&at) {
            return to.clone_from(now);
        }
        let went = |k: &String| was.contains_key(k) || said.contains(&at.field(k));
        to.retain(|k, _| now.contains_key(k) || !went(k));
        for (k, v) in now {
            if was.get(k) != Some(v) || said.contains(&at.field(k)) {
                to.insert(k.clone(), *v);
            }
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let mut any = false;
        for k in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
            if a.get(k) != b.get(k) {
                out(at.field(k));
                any = true;
            }
        }
        if any {
            out(at);
        }
        any
    }
}

/// The angles are the ones people edit; an exact rotation follows
/// ([`Transform::set_rot`]).
impl Fields for Transform {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        let Transform {
            pos,
            rot,
            quat: _,
            scale,
        } = now;
        Fields::write(&was.pos, pos, &mut to.pos, at.field("pos"), said);
        Fields::write(&was.scale, scale, &mut to.scale, at.field("scale"), said);
        let mut angles = to.rot;
        Fields::write(&was.rot, rot, &mut angles, at.field("rot"), said);
        to.set_rot(angles);
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let Transform {
            pos,
            rot,
            quat: _,
            scale,
        } = a;
        Fields::differ(pos, &b.pos, at.field("pos"), out)
            | Fields::differ(rot, &b.rot, at.field("rot"), out)
            | Fields::differ(scale, &b.scale, at.field("scale"), out)
    }
}

/// A platform's column starts from what the entity has there already (its
/// own variant, or the one it follows), as the panel's does.
impl Fields for PlatformVariants {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if said.contains(&at) {
            return to.clone_from(now);
        }
        let mut any = false;
        for t in Target::EVERY {
            let here = at.field(t.key());
            let of = |v: &PlatformVariants| v.get(t).cloned().unwrap_or_default();
            let (w, n) = (of(was), of(now));
            let whole = said.contains(&here) || said.contains(&here.has());
            if was.own(t) != now.own(t) && now.own(t).is_none() || whole {
                to.get_mut(t).clone_from(&now.own(t).cloned());
                any = true;
                continue;
            }
            // (One that follows another's change is written by that one.)
            let mut v = of(to);
            let had = v.clone();
            if was.own(t) != now.own(t) {
                Variant::write(&w, &n, &mut v, here, said);
            } else {
                Variant::write(&n, &n, &mut v, here, said);
            }
            if v != had {
                *to.get_mut(t) = Some(v);
                any = true;
            }
        }
        if any {
            to.prune();
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let mut any = false;
        for t in Target::EVERY {
            let of = |v: &PlatformVariants| v.get(t).cloned().unwrap_or_default();
            any |= Variant::differ(&of(a), &of(b), at.field(t.key()), out);
        }
        if any {
            out(at);
        }
        any
    }
}

/// What an instance changes in a part goes to the instances of the same
/// prefab, by the part's name; an instance of another has no such part.
impl Fields for PrefabInstance {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        let PrefabInstance { path, overrides } = now;
        let another = was.path != *path;
        if (another || said.contains(&at.field("path"))) && to.path != *path {
            // (What was changed was of the other prefab's parts.)
            to.path.clone_from(path);
            to.overrides.clear();
            if another {
                to.overrides.clone_from(overrides);
            }
        }
        if another || to.path != *path {
            return;
        }
        // (Those only `to` changes too: the prefab's own can be given.)
        let mut targets: Vec<String> = Vec::new();
        for o in was.overrides.iter().chain(overrides).chain(&to.overrides) {
            if !targets.contains(&o.target) {
                targets.push(o.target.clone());
            }
        }
        for target in &targets {
            let of = |i: &PrefabInstance| override_of(i, target);
            let here = at.field(target);
            edit_override(to, target, |to| {
                Override::write(&of(was), &of(now), to, here, said)
            });
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let PrefabInstance { path, overrides } = a;
        if Fields::differ(path, &b.path, at.field("path"), out) {
            return true;
        }
        let mut any = false;
        for o in overrides.iter().chain(&b.overrides) {
            let of = |i: &PrefabInstance| override_of(i, &o.target);
            any |= Override::differ(&of(a), &of(b), at.field(&o.target), out);
        }
        any
    }
}

/// What `inst` changes in the part `target`; nothing when it has no such
/// entry.
pub fn override_of(inst: &PrefabInstance, target: &str) -> Override {
    let own = inst.overrides.iter().find(|o| o.target == target);
    own.cloned().unwrap_or_else(|| Override {
        target: target.to_string(),
        ..Override::default()
    })
}

/// Edit what `inst` changes in the part `target`: its entry is made when it
/// is needed, and goes when it changes nothing any more.
pub fn edit_override(inst: &mut PrefabInstance, target: &str, edit: impl FnOnce(&mut Override)) {
    let before = override_of(inst, target);
    let mut o = before.clone();
    edit(&mut o);
    if o == before {
        return;
    }
    match inst.overrides.iter().position(|o| o.target == target) {
        Some(i) if o.is_empty() => {
            inst.overrides.remove(i);
        }
        Some(i) => inst.overrides[i] = o,
        None if o.is_empty() => {}
        None => inst.overrides.push(o),
    }
}

impl Fields for Override {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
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
        } = now;
        Fields::write(
            &was.material,
            material,
            &mut to.material,
            at.field("material"),
            said,
        );
        Fields::write(&was.tint, tint, &mut to.tint, at.field("tint"), said);
        Fields::write(
            &was.visible,
            visible,
            &mut to.visible,
            at.field("visible"),
            said,
        );
        Fields::write(&was.props, props, &mut to.props, at.field("props"), said);
        Fields::write(
            &was.blocks,
            blocks,
            &mut to.blocks,
            at.field("blocks"),
            said,
        );
        Fields::write(
            &was.transform,
            transform,
            &mut to.transform,
            at.field("transform"),
            said,
        );
        Fields::write(
            &was.shadow,
            shadow,
            &mut to.shadow,
            at.field("shadow"),
            said,
        );
        Fields::write(
            &was.collider,
            collider,
            &mut to.collider,
            at.field("collider"),
            said,
        );
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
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
        } = a;
        let any = Fields::differ(material, &b.material, at.field("material"), out)
            | Fields::differ(tint, &b.tint, at.field("tint"), out)
            | Fields::differ(visible, &b.visible, at.field("visible"), out)
            | Fields::differ(props, &b.props, at.field("props"), out)
            | Fields::differ(blocks, &b.blocks, at.field("blocks"), out)
            | Fields::differ(transform, &b.transform, at.field("transform"), out)
            | Fields::differ(shadow, &b.shadow, at.field("shadow"), out)
            | Fields::differ(collider, &b.collider, at.field("collider"), out);
        if any {
            out(at);
        }
        any
    }
}

/// Its two forms of a rotation are one override.
impl Fields for TransformOverride {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        let TransformOverride {
            pos,
            rot,
            quat,
            scale,
        } = now;
        Fields::write(&was.pos, pos, &mut to.pos, at.field("pos"), said);
        Fields::write(&was.scale, scale, &mut to.scale, at.field("scale"), said);
        let turned = |t: &TransformOverride| t.rot.is_some() || t.quat.is_some();
        let said_it = said.contains(&at.field("rot")) || said.contains(&at.field("rot").has());
        let changed = (was.rot, was.quat) != (*rot, *quat);
        // (Ticked: those with one of their own keep it.)
        let ticked = !turned(was) && turned(to);
        if said_it || changed && !ticked && (turned(to) || !turned(was)) {
            (to.rot, to.quat) = (*rot, *quat);
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let TransformOverride {
            pos,
            rot,
            quat,
            scale,
        } = a;
        let mut any = Fields::differ(pos, &b.pos, at.field("pos"), out)
            | Fields::differ(scale, &b.scale, at.field("scale"), out);
        if (rot, quat) != (&b.rot, &b.quat) {
            out(at.field("rot"));
            any = true;
        }
        any
    }
}

impl Fields for Vec<BlockOverride> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        // An entry with nothing in it is none.
        let mut all: Vec<(&str, usize)> = Vec::new();
        for b in was.iter().chain(now) {
            if !all.contains(&(&b.kind, b.nth)) {
                all.push((&b.kind, b.nth));
            }
        }
        for (kind, nth) in all {
            let of = |list: &[BlockOverride]| {
                let own = list.iter().find(|b| b.kind == kind && b.nth == nth);
                own.cloned().unwrap_or_else(|| BlockOverride {
                    kind: kind.to_string(),
                    nth,
                    ..BlockOverride::default()
                })
            };
            let (w, n, mut t) = (of(was), of(now), of(to));
            let at = at.field(kind).index(nth);
            if was.is_empty() && said.contains(&at) {
                t = n.clone();
            }
            let ticked = w.enabled.is_none() && t.enabled.is_some();
            if w.enabled != n.enabled && !ticked || said.contains(&at.field("enabled")) {
                t.enabled = n.enabled;
            }
            Fields::write(
                &w.fields,
                &n.fields,
                &mut t.fields,
                at.field("fields"),
                said,
            );
            match to.iter().position(|b| b.kind == kind && b.nth == nth) {
                Some(i) if t.is_empty() => {
                    to.remove(i);
                }
                Some(i) => to[i] = t,
                None if t.is_empty() => {}
                None => to.push(t),
            }
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let mut any = false;
        for x in a.iter().chain(b) {
            let of = |list: &[BlockOverride]| {
                let own = list.iter().find(|y| y.kind == x.kind && y.nth == x.nth);
                own.map_or((None, Vec::new()), |b| (b.enabled, b.fields.clone()))
            };
            let at = at.field(&x.kind).index(x.nth);
            let ((on, fields), (on_b, fields_b)) = (of(a), of(b));
            any |= Fields::differ(&on, &on_b, at.field("enabled"), out)
                | Fields::differ(&fields, &fields_b, at.field("fields"), out);
        }
        any
    }
}

impl Fields for Option<ColliderOverride> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        use ColliderOverride::Replace;
        let which = |c: &Self| c.as_ref().map(discriminant);
        let chosen = which(was) != which(now) || said.contains(&at.kind());
        if said.contains(&at) || chosen && which(to) != which(now) {
            to.clone_from(now);
        }
        if let (Some(Replace(was)), Some(Replace(now)), Some(Replace(to))) = (was, now, to) {
            Fields::write(was, now, to, at, said);
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        use ColliderOverride::{Remove, Replace};
        match (a, b) {
            (None, None) | (Some(Remove), Some(Remove)) => false,
            (Some(Replace(a)), Some(Replace(b))) => Fields::differ(a, b, at, out),
            _ => {
                out(at.kind());
                true
            }
        }
    }
}
