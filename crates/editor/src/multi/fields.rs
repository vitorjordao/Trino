//! The fields of what the Inspector edits, one by one (issue #330, ADR 0109):
//! where two values differ, and what an edit of one gives the others.
//!
//! One rule for all of them: **what is written is what changed, and nothing
//! beside it.** An edit reaches the smallest value that has no parts of its own
//! (an axis, a color, a flag, the material of one submesh), and leaves what the
//! others have next to it, in the order they have it. A thing that may be there
//! or not (a component, an override, an element, a tag) comes or goes only when
//! it came or went in the edited one, and a value is written whole only where
//! `said` names it whole. `multi/tests.rs` holds every field to it.
//!
//! Every component is listed here by [`fields!`], which takes it apart whole:
//! a field added to one of them does not compile until it is listed, so an
//! edit of several entities cannot forget it.

use std::collections::BTreeMap;
use std::mem::discriminant;

use trino_scene::art::{
    AutoMask, DecalDef, DecalOn, FoliageArea, FoliageDef, KitRef, LodChain, LoosenDef, MergeDef,
    ProxyDef, RunDef, RunGround,
};
use trino_scene::curve::KeyDef;
use trino_scene::{
    AnimComponent, AnimGraphComponent, BlockOverride, BlockRef, CameraComponent,
    CharacterComponent, ColliderComponent, CurveProp, GlowComponent, GlowModeDef, LampShadowDef,
    LightComponent, LightKindDef, LodAt, LodDef, LodPlatforms, ModelComponent, OutlineComponent,
    Override, ParticlesComponent, PlatformVariants, PrefabInstance, PropField, PropValue,
    RampDirDef, ShadowCastDef, ShadowComponent, ShapeDef, SlotColorDef, SoundComponent,
    SpriteComponent, Swap, Target, Transform, TransformOverride, Variant, VisComponent,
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

    /// That the list here has more elements than another's: an edit of one of
    /// those reaches nobody who lacks it.
    pub fn longer(self) -> At {
        self.field("longer")
    }
}

/// Something edited field by field.
pub trait Fields: Clone {
    /// Give `to` what an edit changed: the fields where `was` (the value
    /// edited, before) and `now` (after) differ, and the ones in `said`,
    /// differ or not. What `to` has no place for is left out.
    ///
    /// `differ` marks no field that this, told of it in `said`, would leave
    /// as it is: a row that shows several values can always be settled.
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]);

    /// Every field where `a` and `b` differ, after those inside it. Do they?
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool;
}

/// Do no two of their fields differ?
pub fn equal<T: Fields>(a: &T, b: &T) -> bool {
    !T::differ(a, b, At::ENTITY, &mut |_| {})
}

/// `==`, where a value that is not equal to itself (it has a NaN) is like
/// another that is not.
fn alike<T: PartialEq>(a: &T, b: &T) -> bool {
    let sound = |x: &T, y: &T| x == y;
    a == b || !sound(a, a) && !sound(b, b)
}

/// What is one value: written whole.
macro_rules! whole {
    ($($ty:ty),* $(,)?) => {$(
        impl Fields for $ty {
            fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
                if !alike(was, now) || said.contains(&at) {
                    to.clone_from(now);
                }
            }
            fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
                let differ = !alike(a, b);
                if differ {
                    out(at);
                }
                differ
            }
        }
    )*};
}

whole! {
    bool, u8, i8, u32, i32, String, [u8; 3], [u8; 4], BlockRef,
    // (The environment fields written whole: a choice, or a mask of a list.)
    Option<MergeDef>, Option<ProxyDef>, Option<DecalOn>, Option<KitRef>, Option<u32>,
    AutoMask, RunGround,
    // (A choice of one, or of none.)
    Option<String>, Option<bool>, Option<LodAt>, Option<[u8; 4]>, Option<f32>,
    GlowModeDef, RampDirDef, ShadowCastDef,
    Option<trino_scene::CellEnvDef>,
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
    ParticlesComponent { effect, playing }
    CameraComponent { fov, near, far }
    LampShadowDef { strength, bias, softness, near }
    ColliderComponent { shape, offset, trigger, layer, one_way }
    LodDef { distance, path, impostor, platforms }
    LodPlatforms { pc, n64, n3ds, web, n64_expanded, n3ds_new }
    Variant { model, material, scale, visible, disabled, decal, masks, merge, proxy, foliage }
    RunDef { kit, name, points, seed, ground }
    LoosenDef { seed, turn, offset, scale }
    FoliageDef { rules, area, density, seed, paint }
    CurveProp { pre, post, keys }
    KeyDef { time, value, in_tangent, out }
}

/// A decal by its fields, all of them as in [`fields!`]: its region not
/// written is the whole texture, a value like any other, not a part that
/// comes and goes.
impl Fields for DecalDef {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if said.contains(&at) {
            return to.clone_from(now);
        }
        let DecalDef {
            material,
            size,
            angle,
            fade,
            order,
            on,
            rect,
        } = now;
        macro_rules! each {
            ($($name:ident)*) => {
                $(Fields::write(&was.$name, $name, &mut to.$name, at.field(stringify!($name)), said);)*
            };
        }
        each! { material size angle fade order on }
        let mut region = region(to.rect);
        Fields::write(
            &self::region(was.rect),
            &self::region(*rect),
            &mut region,
            at.field("rect"),
            said,
        );
        // (The whole texture may be written out too: no edit keeps the spelling
        // it finds, and an edit to it takes its own.)
        if was.rect != *rect && region == self::region(*rect) {
            to.rect = *rect;
        } else if region != self::region(to.rect) {
            to.rect = (region != WHOLE).then_some(region);
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let DecalDef {
            material,
            size,
            angle,
            fade,
            order,
            on,
            rect,
        } = a;
        let mut any = false;
        macro_rules! each {
            ($($name:ident)*) => {
                $(any |= Fields::differ($name, &b.$name, at.field(stringify!($name)), out);)*
            };
        }
        each! { material size angle fade order on }
        any |= Fields::differ(&region(*rect), &region(b.rect), at.field("rect"), out);
        if any {
            out(at);
        }
        any
    }
}

const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

fn region(rect: Option<[f32; 4]>) -> [f32; 4] {
    rect.unwrap_or(WHOLE)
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
/// are, one that loses it takes it from all, and an edit of what is in it, all
/// of it included, goes to those that have it.
pub trait Part: Fields {}

impl Part for SpriteComponent {}
impl Part for ShadowComponent {}
impl Part for CharacterComponent {}
impl Part for OutlineComponent {}
impl Part for GlowComponent {}
impl Part for SoundComponent {}
impl Part for LightComponent {}
impl Part for ParticlesComponent {}
impl Part for CameraComponent {}
impl Part for LampShadowDef {}
impl Part for ColliderComponent {}
impl Part for ModelComponent {}
impl Part for VisComponent {}
impl Part for AnimGraphComponent {}
impl Part for PrefabInstance {}
impl Part for DecalDef {}
impl Part for RunDef {}
impl Part for LoosenDef {}
impl Part for FoliageDef {}
impl Part for [f32; 3] {}
impl Part for [f32; 4] {}

impl<T: Part> Fields for Option<T> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if to.is_some() != now.is_some() {
            if was.is_some() != now.is_some() || said.contains(&at.has()) {
                to.clone_from(now);
            }
        } else if let (Some(now), Some(to)) = (now, to) {
            match said.contains(&at) {
                true => to.clone_from(now),
                false => T::write(was.as_ref().unwrap_or(now), now, to, at, said),
            }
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

/// What was done to a list, by its elements.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Done {
    /// Each is where it was; some have another value.
    Inside,
    /// The one at `from` went to `to`.
    Moved { from: usize, to: usize },
    /// At `at`, `out` of them went and the next `put` of the new list came.
    Cut { at: usize, out: usize, put: usize },
}

impl Done {
    fn between<T: Fields>(was: &[T], now: &[T]) -> Done {
        let pairs = was.iter().zip(now);
        let at = pairs.clone().take_while(|(a, b)| equal(*a, *b)).count();
        let both = was.len().min(now.len()) - at;
        let ends = was.iter().rev().zip(now.iter().rev()).take(both);
        let after = ends.take_while(|(a, b)| equal(*a, *b)).count();
        let (was, now) = (&was[at..was.len() - after], &now[at..now.len() - after]);
        let (out, put) = (was.len(), now.len());
        if out != put {
            return Done::Cut { at, out, put };
        }
        let same = |a: &[T], b: &[T]| a.iter().zip(b).all(|(a, b)| equal(a, b));
        let last = at + out.saturating_sub(1);
        match (was, now) {
            ([first, rest @ ..], [start @ .., end])
                if !rest.is_empty() && equal(first, end) && same(rest, start) =>
            {
                Done::Moved { from: at, to: last }
            }
            ([start @ .., end], [first, rest @ ..])
                if !rest.is_empty() && equal(first, end) && same(rest, start) =>
            {
                Done::Moved { from: last, to: at }
            }
            _ => Done::Inside,
        }
    }
}

/// A list. What was done to one element, or to its place, is done to the same
/// place of the others' lists, where they have it; the rest of each stays. One
/// that came at the end goes to the end of each.
impl<T: Fields> Fields for Vec<T> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if said.contains(&at) || !equal(was, now) && equal(to, was) {
            return to.clone_from(now);
        }
        let has = to.len();
        match Done::between(was, now) {
            Done::Inside => {
                for (i, to) in to.iter_mut().enumerate().take(now.len()) {
                    T::write(&was[i], &now[i], to, at.index(i), said);
                }
            }
            Done::Moved { from, to: place } if from < has => {
                let one = to.remove(from);
                to.insert(place.min(has - 1), one);
            }
            Done::Moved { .. } => {}
            Done::Cut { at, out, put } => {
                let start = if at == was.len() { has } else { at.min(has) };
                let new = now[at..at + put].iter().cloned();
                to.splice(start..(start + out).min(has), new);
            }
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let mut any = a.len() != b.len();
        for (i, (a, b)) in a.iter().zip(b).enumerate() {
            any |= T::differ(a, b, at.index(i), out);
        }
        if a.len() > b.len() {
            out(at.longer());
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

impl<T: Clone> Named<'_, T> {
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
        each: impl Fn(&T, &T, At, &mut dyn FnMut(At)) -> bool,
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
        let any = named.differ(a, b, out, |a, b, at, out| {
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
/// came goes to those without it, after the ones they have, one that went goes
/// from all. (Where the list was the edited one's, it still is.)
pub fn write_set(was: &[String], now: &[String], to: &mut Vec<String>, at: At, said: &[At]) {
    if said.contains(&at) || was != now && *to == was {
        return *to = now.to_vec();
    }
    to.retain(|x| now.contains(x) || !(was.contains(x) || said.contains(&at.field(x))));
    for x in now {
        if (!was.contains(x) || said.contains(&at.field(x))) && !to.contains(x) {
            to.push(x.clone());
        }
    }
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

impl Fields for FoliageArea {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        use FoliageArea::*;
        choose(was, now, to, at, said);
        match (was, now, to) {
            (Box(a), Box(b), Box(size)) => Fields::write(a, b, size, at.field("size"), said),
            (Mesh(a), Mesh(b), Mesh(to)) => Fields::write(a, b, to, at.field("mesh"), said),
            (Map { file: a, size: b }, Map { file: c, size: d }, Map { file, size }) => {
                Fields::write(a, c, file, at.field("file"), said);
                Fields::write(b, d, size, at.field("size"), said);
            }
            // Another kind of area: these numbers are not of it.
            _ => {}
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        use FoliageArea::*;
        // (The Area row is the whole of it, whatever part differs.)
        let any = match (a, b) {
            (Box(a), Box(b)) => Fields::differ(a, b, at.field("size"), out),
            (Mesh(a), Mesh(b)) => Fields::differ(a, b, at.field("mesh"), out),
            (Map { file: a, size: b }, Map { file: c, size: d }) => {
                Fields::differ(a, c, at.field("file"), out)
                    | Fields::differ(b, d, at.field("size"), out)
            }
            _ => {
                out(at.kind());
                true
            }
        };
        if any {
            out(at);
        }
        any
    }
}

impl Fields for VisComponent {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        use VisComponent::*;
        choose(was, now, to, at, said);
        macro_rules! write {
            ($($name:ident: $a:ident $b:ident $to:ident),*) => {$(
                Fields::write($a, $b, $to, at.field(stringify!($name)), said);
            )*};
        }
        match (was, now, to) {
            (
                Cell {
                    size: a,
                    groups: b,
                    exterior: c,
                    environment: d,
                },
                Cell {
                    size: e,
                    groups: f,
                    exterior: g,
                    environment: h,
                },
                Cell {
                    size,
                    groups,
                    exterior,
                    environment,
                },
            ) => {
                write!(size: a e size, exterior: c g exterior, environment: d h environment);
                write_set(b, f, groups, at.field("groups"), said);
            }
            (
                Portal {
                    size: s,
                    a,
                    b,
                    open: c,
                    preload: d,
                    limit: e,
                    stand_in: f,
                },
                Portal {
                    size: t,
                    a: g,
                    b: h,
                    open: i,
                    preload: j,
                    limit: k,
                    stand_in: l,
                },
                Portal {
                    size,
                    a: m,
                    b: n,
                    open,
                    preload,
                    limit,
                    stand_in,
                },
            ) => {
                write!(size: s t size, a: a g m, b: b h n, open: c i open);
                write!(preload: d j preload, limit: e k limit, stand_in: f l stand_in);
            }
            _ => {}
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        use VisComponent::*;
        match (a, b) {
            (
                Cell {
                    size: a,
                    groups: b,
                    exterior: c,
                    environment: d,
                },
                Cell {
                    size: e,
                    groups: f,
                    exterior: g,
                    environment: h,
                },
            ) => {
                Fields::differ(a, e, at.field("size"), out)
                    | differ_set(b, f, at.field("groups"), out)
                    | Fields::differ(c, g, at.field("exterior"), out)
                    | Fields::differ(d, h, at.field("environment"), out)
            }
            (
                Portal {
                    size: s,
                    a,
                    b,
                    open: c,
                    preload: d,
                    limit: e,
                    stand_in: f,
                },
                Portal {
                    size: t,
                    a: g,
                    b: h,
                    open: i,
                    preload: j,
                    limit: k,
                    stand_in: l,
                },
            ) => {
                Fields::differ(s, t, at.field("size"), out)
                    | Fields::differ(a, g, at.field("a"), out)
                    | Fields::differ(b, h, at.field("b"), out)
                    | Fields::differ(c, i, at.field("open"), out)
                    | Fields::differ(d, j, at.field("preload"), out)
                    | Fields::differ(e, k, at.field("limit"), out)
                    | Fields::differ(f, l, at.field("stand_in"), out)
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

/// Levels written by hand are a list, edited one by one; `Auto` is a choice.
impl Fields for LodChain {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if let (LodChain::Levels(was), LodChain::Levels(now), LodChain::Levels(to)) =
            (was, now, &mut *to)
        {
            return Fields::write(was, now, to, at, said);
        }
        if was != now || said.contains(&at) {
            to.clone_from(now);
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        match (a, b) {
            (LodChain::Levels(a), LodChain::Levels(b)) => Fields::differ(a, b, at, out),
            _ => {
                let differ = a != b;
                if differ {
                    out(at);
                }
                differ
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
            palette_tint,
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
            let slots = at.field("palette");
            let given = said.contains(&slots) || said.contains(&slots.index(slot.into()));
            if was == now && !given {
                continue;
            }
            let place = to.palette.iter().position(|d| d.slot == slot);
            match (place, now) {
                (Some(i), Some(now)) => to.palette[i] = now,
                (Some(i), None) => _ = to.palette.remove(i),
                (None, Some(now)) => {
                    let after = to.palette.iter().position(|d| d.slot > slot);
                    to.palette.insert(after.unwrap_or(to.palette.len()), now);
                }
                (None, None) => {}
            }
        }
        if to.path != *path {
            return;
        }
        // (Named by the palette's tint groups: one list, of one mesh.)
        if was.palette_tint != *palette_tint || said.contains(&at.field("palette_tint")) {
            to.palette_tint.clone_from(palette_tint);
        }
        if !another {
            Fields::write(&was.anim, anim, &mut to.anim, at.field("anim"), said);
        }
        Fields::write(&was.lod, lod, &mut to.lod, at.field("lod"), said);
        let at = at.field("materials");
        // (A list that says nothing is no list: one submesh put back to the
        // model's own is a change of that one, whatever is left of the list.)
        let of = |list: &[String], i: usize| list.get(i).cloned().unwrap_or_default();
        let n = was.materials.len().max(materials.len());
        for i in 0..n.max(to.materials.len()) {
            let now = of(materials, i);
            let given = said.contains(&at) || said.contains(&at.index(i));
            if !given && of(&was.materials, i) == now || of(&to.materials, i) == now {
                continue;
            }
            let long = n.max(to.materials.len());
            to.materials.resize(long, String::new());
            to.materials[i] = now;
            if to.materials.iter().all(String::is_empty) {
                to.materials.clear();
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
            palette_tint,
            materials,
        } = a;
        let another = Fields::differ(path, &b.path, at.field("path"), out);
        let mut any = another
            | Fields::differ(material, &b.material, at.field("material"), out)
            | Fields::differ(tint, &b.tint, at.field("tint"), out);
        // (What is of another mesh is no other value of the same thing.)
        if !another {
            any |= Fields::differ(anim, &b.anim, at.field("anim"), out)
                | Fields::differ(lod, &b.lod, at.field("lod"), out);
        }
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
        if !another && *palette_tint != b.palette_tint {
            out(at.field("palette_tint"));
            any = true;
        }
        let mut other = false;
        let slots = materials.len().max(b.materials.len());
        for i in 0..if another { 0 } else { slots } {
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
        let another = Fields::differ(graph, &b.graph, at.field("graph"), out);
        let mut any =
            another | Fields::differ(root_motion, &b.root_motion, at.field("root_motion"), out);
        // (A parameter of another graph is another one, whatever its name.)
        if !another {
            any |= Fields::differ(state, &b.state, at.field("state"), out)
                | Fields::differ(params, &b.params, at.field("params"), out);
        }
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
            let had = was.get(k).is_some_and(|w| same(*w, *v));
            if !had || said.contains(&at.field(k)) {
                to.insert(k.clone(), *v);
            }
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let mut any = false;
        for k in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
            let alike = matches!((a.get(k), b.get(k)), (Some(x), Some(y)) if same(*x, *y));
            if !alike {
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
        if (to.rot, to.quat) == (was.rot, was.quat) && angles == *rot {
            (to.rot, to.quat) = (*rot, now.quat);
        } else {
            to.set_rot(angles);
        }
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

/// A target's variant is compared and written as what the target shows (its
/// own variant, or the one it follows), as the panel's does. One with nothing
/// in it left is none: that it went is no change by itself, the field that
/// emptied it is. Having one of its own is a field ([`At::has`]) only where
/// both show the same: one that says what its fallback says keeps the target
/// as it is when the fallback changes. (To follow another again is
/// `multi::Edit::each`.)
impl Fields for PlatformVariants {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        if said.contains(&at) {
            return to.clone_from(now);
        }
        let shown = |v: &PlatformVariants, t| v.get(t).cloned().unwrap_or_default();
        let before = to.clone();
        for t in Target::EVERY {
            let here = at.field(t.key());
            let own = [was, now, &before].map(|v| v.own(t).is_some());
            // (One that follows another's change is written by that one.)
            let n = shown(now, t);
            let w = match was.own(t) == now.own(t) {
                true => n.clone(),
                false => shown(was, t),
            };
            let mut v = shown(&before, t);
            let had = v.clone();
            Variant::write(&w, &n, &mut v, here, said);
            let given = said.contains(&here.has());
            *to.get_mut(t) = if given && !own[1] {
                None
            } else if given || !own[0] && own[1] {
                Some(v)
            } else if own[0] && !own[1] || said.contains(&here) && !own[1] {
                // It follows its fallback again where that shows the same.
                *to.get_mut(t) = None;
                (!equal(&shown(to, t), &v)).then_some(v)
            } else if own[2] || !equal(&v, &had) {
                Some(v)
            } else {
                None
            };
        }
        if *to != before {
            to.prune();
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let mut any = false;
        for t in Target::EVERY {
            let shown = |v: &PlatformVariants| v.get(t).cloned().unwrap_or_default();
            let here = at.field(t.key());
            if Variant::differ(&shown(a), &shown(b), here, out) {
                any = true;
            } else if a.own(t).is_some() != b.own(t).is_some() {
                out(here.has());
                any = true;
            }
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
        if another || to.path != *path || said.is_empty() && was.overrides == *overrides {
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
        if said.contains(&at) {
            return to.clone_from(now);
        }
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
        } = now;
        Fields::write(&was.fixed, fixed, &mut to.fixed, at.field("static"), said);
        Fields::write(&was.merge, merge, &mut to.merge, at.field("merge"), said);
        Fields::write(&was.decal, decal, &mut to.decal, at.field("decal"), said);
        Fields::write(&was.paint, paint, &mut to.paint, at.field("paint"), said);
        Fields::write(
            &was.material,
            material,
            &mut to.material,
            at.field("material"),
            said,
        );
        Fields::write(&was.tint, tint, &mut to.tint, at.field("tint"), said);
        // (A list, given whole.)
        let tints = at.field("palette_tint");
        if was.palette_tint != *palette_tint || said.contains(&tints) {
            to.palette_tint.clone_from(palette_tint);
        }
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
        Fields::write(&was.model, model, &mut to.model, at.field("model"), said);
        Fields::write(&was.light, light, &mut to.light, at.field("light"), said);
        let gone = at.field("removed");
        Fields::write(&was.removed, removed, &mut to.removed, gone, said);
        // (Entities, and not values: they are given whole, and never in the
        // place of others that this one adds for itself, unless it is asked.)
        let same = to.added == was.added;
        if said.contains(&at.field("added")) || same && !alike(&was.added, added) {
            to.added.clone_from(added);
        }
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
            model,
            light,
            fixed,
            merge,
            decal,
            paint,
            palette_tint,
            removed,
            added,
        } = a;
        let any = Fields::differ(material, &b.material, at.field("material"), out)
            | Fields::differ(fixed, &b.fixed, at.field("static"), out)
            | Fields::differ(merge, &b.merge, at.field("merge"), out)
            | Fields::differ(decal, &b.decal, at.field("decal"), out)
            | Fields::differ(paint, &b.paint, at.field("paint"), out)
            | Fields::differ(tint, &b.tint, at.field("tint"), out)
            | Fields::differ(visible, &b.visible, at.field("visible"), out)
            | Fields::differ(props, &b.props, at.field("props"), out)
            | Fields::differ(blocks, &b.blocks, at.field("blocks"), out)
            | Fields::differ(transform, &b.transform, at.field("transform"), out)
            | Fields::differ(shadow, &b.shadow, at.field("shadow"), out)
            | Fields::differ(collider, &b.collider, at.field("collider"), out)
            | Fields::differ(model, &b.model, at.field("model"), out)
            | Fields::differ(light, &b.light, at.field("light"), out)
            | Fields::differ(removed, &b.removed, at.field("removed"), out);
        let more = !alike(added, &b.added);
        if more {
            out(at.field("added"));
        }
        let tinted = *palette_tint != b.palette_tint;
        if tinted {
            out(at.field("palette_tint"));
        }
        let any = any || more || tinted;
        if any {
            out(at);
        }
        any
    }
}

/// The rotation a part is given, its angles worked out where only the exact
/// one is written.
pub fn turned(t: &TransformOverride) -> Option<Transform> {
    (t.rot.is_some() || t.quat.is_some()).then(|| t.over(Transform::default()))
}

/// Its two forms of a rotation are one override, and three angles.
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
        let at = at.field("rot");
        let has = turned(to).is_some();
        let came = turned(was).is_some() != turned(now).is_some() || said.contains(&at.has());
        let like = (to.rot, to.quat) == (was.rot, was.quat);
        if said.contains(&at) || like || came && has != turned(now).is_some() {
            (to.rot, to.quat) = (*rot, *quat);
        } else if let (Some(n), Some(mut t)) = (turned(now), turned(to)) {
            let mut angles = t.rot;
            let w = turned(was).unwrap_or(n);
            Fields::write(&w.rot, &n.rot, &mut angles, at, said);
            if angles.map(f32::to_bits) != t.rot.map(f32::to_bits) {
                t.set_rot(angles);
                to.set_rotation(&t);
            }
        }
    }
    fn differ(a: &Self, b: &Self, at: At, out: &mut dyn FnMut(At)) -> bool {
        let TransformOverride {
            pos,
            rot: _,
            quat: _,
            scale,
        } = a;
        let angles = |t: &TransformOverride| turned(t).map(|t| t.rot);
        Fields::differ(pos, &b.pos, at.field("pos"), out)
            | Fields::differ(scale, &b.scale, at.field("scale"), out)
            | Fields::differ(&angles(a), &angles(b), at.field("rot"), out)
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

impl<T: Fields + Clone> Fields for Option<Swap<T>> {
    fn write(was: &Self, now: &Self, to: &mut Self, at: At, said: &[At]) {
        use Swap::Replace;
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
        use Swap::{Remove, Replace};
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
