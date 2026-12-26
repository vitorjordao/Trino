//! Lights a scene authored (issue #176, ADR 0088): what the bake keeps of an
//! entity's `light`, and which of them a frame gets.
//!
//! A level has hundreds of lamps; a target evaluates
//! [`Caps::max_local_lights`] (8 on the PC and the Web, 4 on the 3DS, 2 on
//! the N64). [`LightPicker`] keeps the most relevant ones from frame to
//! frame, so that a small move of the camera never swaps two lamps back and
//! forth, and fades one out before the next takes its place:
//!
//! ```ignore
//! // Once: a picker beside the game's state (it is presentation, not hashed).
//! picker: LightPicker,
//! // Each frame, after `set_camera` and before the draws:
//! let view = LightView::new(&camera, screen);
//! let sources = world.light_sources(level::LIGHTS, u64::MAX);
//! self.picker.pick(&view, r.caps(), dt, sources);
//! self.picker.apply(r);
//! ```
//!
//! The lights follow their entity: [`crate::EntityStore::light_sources`]
//! reads its matrix, and one that was despawned or hidden is dark in the
//! same frame. A scene that never moves is read by [`node_lights`].
//!
//! Two things the picker can't know. **A cut of the camera** (another shot, a
//! teleport, another level) wants [`LightPicker::clear`] before the next
//! `pick`, or the lamps of the old place fade out in the new one. **Lights of
//! the game's own** (a flash, a spell) share the target's places, and
//! [`LightPicker::apply`] *replaces* what [`Renderer::set_local_lights`] and
//! [`Renderer::set_light_shadows`] held: keep room for them, then hand over
//! both lists as one, the game's first:
//!
//! ```
//! use trino_core::lamp_shadow::MAX_SHADOWED_LIGHTS;
//! use trino_core::light::MAX_LOCAL_LIGHTS;
//! use trino_core::{Caps, LightPicker, LightShadow, LightSource, LightView, LocalLight, Renderer};
//!
//! fn light_the_frame(
//!     r: &mut dyn Renderer,
//!     picker: &mut LightPicker,
//!     view: &LightView,
//!     dt: f32,
//!     lamps: impl Iterator<Item = LightSource>,
//!     flash: LocalLight,
//! ) {
//!     let all = *r.caps();
//!     let caps = Caps {
//!         max_local_lights: all.max_local_lights.saturating_sub(1),
//!         max_shadowed_lights: all.max_shadowed_lights.saturating_sub(1),
//!         ..all
//!     };
//!     picker.pick(view, &caps, dt, lamps);
//!     let mut lights = [flash; MAX_LOCAL_LIGHTS];
//!     let mut n = 1;
//!     for (to, l) in lights[1..].iter_mut().zip(picker.lights()) {
//!         *to = *l;
//!         n += 1;
//!     }
//!     r.set_local_lights(&lights[..n]);
//!     let mut shadows = [LightShadow::of(&flash); MAX_SHADOWED_LIGHTS];
//!     let mut n = 1;
//!     for (to, s) in shadows[1..].iter_mut().zip(picker.shadows()) {
//!         *to = s;
//!         n += 1;
//!     }
//!     r.set_light_shadows(&shadows[..n]);
//! }
//! ```
//!
//! Every field is presentation: nothing here belongs in a game's hashed
//! state.

use crate::caps::Caps;
use crate::lamp_shadow::{LightShadow, MAX_SHADOWED_LIGHTS};
use crate::light::{LightKind, LocalLight, MAX_LOCAL_LIGHTS};
use crate::math::{Color, Vec2, Vec3};
use crate::math3d::{Mat34, cos, sin, sqrt};
use crate::render::Renderer;
use crate::render3d::Camera3;
use crate::scene::SceneNode;

/// Bytes of a light in the TSCN's lights section (v16): `u32` node, `u8`
/// kind (0 point, 1 spot), `u8` 0, `u8` shadow softness, `u8` 0, color
/// `rgba`, then `f32` intensity, radius, inner and outer half-angles
/// (radians), shadow strength (0 = casts none), bias and near.
pub const SCENE_LIGHT_BYTES: usize = 40;

/// Most lights one scene holds ([`SceneNode::light`] is 16 bits).
pub const MAX_SCENE_LIGHTS: usize = u16::MAX as usize - 1;

/// The shadow a scene's light asks for ([`LightShadow`]'s own fields).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LampShadow {
    /// 0 = the light casts none.
    pub strength: f32,
    pub bias: f32,
    pub softness: u8,
    pub near: f32,
}

impl LampShadow {
    /// The light casts no shadow.
    pub const NONE: LampShadow = LampShadow {
        strength: 0.0,
        bias: 0.0,
        softness: 0,
        near: 0.0,
    };
}

/// A light of a scene, in the space of the node that carries it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SceneLight {
    /// Its node: the index `BakedScene::node` and the exported `NODES` share.
    pub node: u32,
    /// `pos` is the node's origin and a spot shines along the node's +Z.
    /// Intensity, radius and angles are the world's: a node's scale does not
    /// change them.
    pub light: LocalLight,
    pub shadow: LampShadow,
}

impl SceneLight {
    /// The light of a node at world matrix `m`.
    pub fn at(&self, m: &Mat34) -> LocalLight {
        LocalLight {
            pos: m.transform_point(self.light.pos),
            kind: match self.light.kind {
                LightKind::Point => LightKind::Point,
                LightKind::Spot { dir, inner, outer } => LightKind::Spot {
                    dir: m.transform_dir(dir).normalized(),
                    inner,
                    outer,
                },
            },
            ..self.light
        }
    }

    /// Its record in a TSCN.
    pub fn to_bytes(&self) -> [u8; SCENE_LIGHT_BYTES] {
        let (kind, inner, outer) = match self.light.kind {
            LightKind::Point => (0, 0.0, 0.0),
            LightKind::Spot { inner, outer, .. } => (1, inner, outer),
        };
        let (l, s) = (&self.light, &self.shadow);
        let mut b = [0; SCENE_LIGHT_BYTES];
        b[..4].copy_from_slice(&self.node.to_le_bytes());
        b[4] = kind;
        b[6] = s.softness;
        b[8..12].copy_from_slice(&[l.color.r, l.color.g, l.color.b, l.color.a]);
        let f = [
            l.intensity,
            l.radius,
            inner,
            outer,
            s.strength,
            s.bias,
            s.near,
        ];
        for (at, v) in b[12..].as_chunks_mut::<4>().0.iter_mut().zip(f) {
            *at = v.to_le_bytes();
        }
        b
    }

    /// The light a record holds.
    pub fn from_bytes(b: &[u8; SCENE_LIGHT_BYTES]) -> SceneLight {
        let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let f = |k: usize| f32::from_bits(word(12 + k * 4));
        SceneLight {
            node: word(0),
            light: LocalLight {
                kind: match b[4] {
                    0 => LightKind::Point,
                    _ => LightKind::Spot {
                        dir: Vec3::new(0.0, 0.0, 1.0),
                        inner: f(2),
                        outer: f(3),
                    },
                },
                pos: Vec3::ZERO,
                color: Color::rgba(b[8], b[9], b[10], b[11]),
                intensity: f(0),
                radius: f(1),
            },
            shadow: LampShadow {
                strength: f(4),
                bias: f(5),
                softness: b[6],
                near: f(6),
            },
        }
    }
}

/// A scene's lights: exported code's (`LIGHTS`) or a baked blob's
/// ([`crate::BakedScene::lights`]). [`SceneNode::light`] counts into it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SceneLights {
    List(&'static [SceneLight]),
    /// Records of [`SCENE_LIGHT_BYTES`], ascending by node.
    Packed(&'static [u8]),
}

impl SceneLights {
    pub const NONE: SceneLights = SceneLights::List(&[]);

    pub fn len(&self) -> usize {
        match self {
            SceneLights::List(l) => l.len(),
            SceneLights::Packed(b) => b.len() / SCENE_LIGHT_BYTES,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Light `i`, `None` past the end.
    pub fn get(&self, i: usize) -> Option<SceneLight> {
        match self {
            SceneLights::List(l) => l.get(i).copied(),
            SceneLights::Packed(b) => b.as_chunks().0.get(i).map(SceneLight::from_bytes),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = SceneLight> {
        let l = *self;
        (0..l.len()).filter_map(move |i| l.get(i))
    }

    /// The light a [`SceneNode::light`] or [`crate::Entity::light`] names
    /// (0 = none).
    pub fn of(&self, light: u16) -> Option<SceneLight> {
        self.get((light as usize).checked_sub(1)?)
    }
}

/// The records of a lights section (`u32 count`, then the records), none
/// when it is damaged.
pub(crate) fn section_records(data: &[u8]) -> &[u8] {
    let Some((head, records)) = data.split_first_chunk::<4>() else {
        return &[];
    };
    let want = (u32::from_le_bytes(*head) as usize).checked_mul(SCENE_LIGHT_BYTES);
    if want == Some(records.len()) {
        records
    } else {
        &[]
    }
}

/// What a [`SceneNode::light`] holds for `node`: 1 + its light's index in
/// `records`, 0 without one. The node itself says it (`BakedScene::node`): this
/// is what [`section_is_whole`] holds that to.
fn light_of(records: &[u8], node: u32) -> u16 {
    let records = records.as_chunks::<SCENE_LIGHT_BYTES>().0;
    let node_of = |r: &[u8; SCENE_LIGHT_BYTES]| u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
    records
        .binary_search_by_key(&node, node_of)
        .map_or(0, |i| u16::try_from(i + 1).unwrap_or(0))
}

/// Whether every record of a lights section is one the bake writes: one per
/// node, ascending, of the scene's nodes, every number finite and in its
/// range (a radius of 0 is a lamp that lights nothing, not damage), and each
/// node's own word (`word_of`) naming its record.
pub(crate) fn section_is_whole(
    data: &[u8],
    node_count: usize,
    word_of: impl Fn(usize) -> u16,
) -> bool {
    let records = section_records(data);
    let count = data.first_chunk::<4>().map(|c| u32::from_le_bytes(*c));
    if count != Some((records.len() / SCENE_LIGHT_BYTES) as u32)
        || records.len() / SCENE_LIGHT_BYTES > MAX_SCENE_LIGHTS
    {
        return false;
    }
    if (0..node_count).any(|i| word_of(i) != light_of(records, i as u32)) {
        return false;
    }
    let mut next = 0;
    records.as_chunks::<SCENE_LIGHT_BYTES>().0.iter().all(|r| {
        let l = SceneLight::from_bytes(r);
        let placed = l.node >= next && (l.node as usize) < node_count;
        next = l.node.saturating_add(1);
        let finite = r[12..]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|f| f32::from_le_bytes(*f).is_finite());
        let (inner, outer) = match l.light.kind {
            LightKind::Point => (0.0, 0.0),
            LightKind::Spot { inner, outer, .. } => (inner, outer),
        };
        // (90 degrees, and a rounding of it.)
        let cone = 0.0 <= inner && inner <= outer && outer <= 1.571;
        let light = l.light.radius >= 0.0 && l.light.intensity >= 0.0;
        let s = &l.shadow;
        let shadow = (0.0..=1.0).contains(&s.strength) && s.bias >= 0.0 && s.near >= 0.0;
        placed && r[4] <= 1 && finite && cone && light && shadow
    })
}

/// One light offered to a [`LightPicker`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LightSource {
    /// The same light keeps its id from frame to frame, and no other has it.
    pub id: u32,
    /// In the world.
    pub light: LocalLight,
    pub shadow: LampShadow,
    /// In a cell the camera doesn't see: it ranks after the lights in view.
    pub hidden: bool,
}

/// The lights of `nodes` under `root`, as they were authored (`visible`: the
/// mask of [`crate::vis::Cells::visible`], `u64::MAX` without cells). A game
/// that moves its nodes keeps them in an [`crate::EntityStore`], whose
/// [`light_sources`](crate::EntityStore::light_sources) follow them.
pub fn node_lights<'a>(
    nodes: &'a [SceneNode],
    lights: SceneLights,
    root: &'a Mat34,
    visible: u64,
) -> impl Iterator<Item = LightSource> + 'a {
    let lit = nodes.iter().enumerate().filter(|(_, n)| n.light != 0);
    lit.filter_map(move |(i, n)| {
        let l = lights.of(n.light)?;
        Some(LightSource {
            id: i as u32,
            light: l.at(&root.mul(&n.matrix)),
            shadow: l.shadow,
            hidden: !crate::vis::in_view(n.cell, visible),
        })
    })
}

/// Where the lights are ranked from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LightView {
    /// What a light's distance is measured from.
    pub origin: Vec3,
    /// The cone around the picture: apex, axis, `cos` and `sin` of its
    /// half-angle (`sin` < 0: every light is in view).
    eye: Vec3,
    forward: Vec3,
    cos: f32,
    sin: f32,
}

impl LightView {
    /// What `camera` sees on a picture of `screen` pixels, measured from the
    /// eye.
    pub fn new(camera: &Camera3, screen: Vec2) -> LightView {
        let half = (camera.fov_y * 0.5).clamp(0.0, 1.55);
        let up = sin(half) / cos(half).max(1e-3);
        let side = up * screen.x / screen.y.max(1.0);
        let h2 = up * up + side * side;
        let cos = 1.0 / sqrt(1.0 + h2);
        LightView {
            origin: camera.eye,
            eye: camera.eye,
            forward: (camera.target - camera.eye).normalized(),
            cos,
            sin: sqrt(h2) * cos,
        }
    }

    /// The lights around `point`, whatever the camera sees: what lights a
    /// group of draws of its own (a room, a character), with its own picker.
    pub fn around(point: Vec3) -> LightView {
        LightView {
            origin: point,
            eye: point,
            forward: Vec3::ZERO,
            cos: 0.0,
            sin: -1.0,
        }
    }

    /// Measured from `point` instead of the eye: the character a camera
    /// follows from afar.
    pub fn measured_from(self, point: Vec3) -> LightView {
        LightView {
            origin: point,
            ..self
        }
    }

    /// Whether what a light at `pos` reaches can be in the picture (never
    /// `false` when it is).
    pub fn sees(&self, pos: Vec3, radius: f32) -> bool {
        if self.sin < 0.0 {
            return true;
        }
        let d = pos - self.eye;
        let along = d.dot(self.forward);
        let aside = sqrt((d.dot(d) - along * along).max(0.0));
        // Behind the apex, the apex is the nearest point of the cone.
        let away = if along * self.cos + aside * self.sin < 0.0 {
            sqrt(d.dot(d))
        } else {
            aside * self.cos - along * self.sin
        };
        away <= radius
    }

    /// Whether what `s` lights can be in the picture: every light that does
    /// ranks before every one that doesn't, whatever they weigh.
    pub fn shows(&self, s: &LightSource) -> bool {
        !s.hidden && self.sees(s.light.pos, s.light.radius)
    }

    /// How much a light matters here among those that [`show`](Self::shows)
    /// (or among those that don't): its strength, halved at its own reach away.
    pub fn weight(&self, s: &LightSource) -> f32 {
        let l = &s.light;
        let c = l.color;
        let bright = (c.r as f32 * 2.0 + c.g as f32 * 5.0 + c.b as f32) / 2040.0;
        let d = l.pos - self.origin;
        let r2 = l.radius * l.radius;
        l.intensity * bright * r2 / (d.dot(d) + r2)
    }
}

/// One light the picker holds.
#[derive(Clone, Copy, Debug)]
// (No console marks shadows: see `pick_shadows`.)
#[cfg_attr(any(target_os = "none", target_os = "horizon"), allow(dead_code))]
struct Slot {
    source: LightSource,
    weight: f32,
    /// [`LightView::shows`] it: it ranks before those that don't.
    shows: bool,
    /// How far it has faded in, 0 to 1; its shadow apart.
    level: f32,
    shade: f32,
    used: bool,
    /// Among the chosen: it fades in, and holds its place by the margin.
    on: bool,
    shaded: bool,
    seen: bool,
    /// An empty slot another light just left: the next one fades in.
    handed: bool,
}

const NO_LIGHT: LocalLight = LocalLight::point(Vec3::ZERO, Color::BLACK, 0.0);

impl Slot {
    const EMPTY: Slot = Slot {
        source: LightSource {
            id: 0,
            light: NO_LIGHT,
            shadow: LampShadow::NONE,
            hidden: false,
        },
        weight: 0.0,
        shows: false,
        level: 0.0,
        shade: 0.0,
        used: false,
        on: false,
        shaded: false,
        seen: false,
        handed: false,
    };
}

/// Picks the lights of a frame out of a scene's, the same ones from frame to
/// frame while the camera moves a little (see the module docs).
#[derive(Clone, Debug)]
pub struct LightPicker {
    /// A light takes another's place when it weighs this many times as much
    /// ([`LightView::weight`]).
    pub margin: f32,
    /// Seconds a light takes to fade out, and the next one in. 0 cuts.
    pub fade: f32,
    slots: [Slot; MAX_LOCAL_LIGHTS],
    /// The last frame's most lights ([`NO_FRAME`]: there was none).
    cap: u8,
    lights: [LocalLight; MAX_LOCAL_LIGHTS],
    ids: [u32; MAX_LOCAL_LIGHTS],
    count: u8,
    shadows: [Option<LightShadow>; MAX_SHADOWED_LIGHTS],
}

/// A light's rank: whether it shows, then its weight (with the margin of one
/// that is held). The margin never lifts a light out of the picture over one
/// in it.
type Rank = (bool, f32);

fn above(a: Rank, b: Rank) -> bool {
    if a.0 == b.0 { a.1 > b.1 } else { a.0 }
}

/// [`LightPicker::cap`] before the first frame.
const NO_FRAME: u8 = u8::MAX;

impl Default for LightPicker {
    fn default() -> Self {
        Self::new()
    }
}

impl LightPicker {
    pub const fn new() -> LightPicker {
        LightPicker {
            margin: 1.25,
            fade: 0.2,
            slots: [Slot::EMPTY; MAX_LOCAL_LIGHTS],
            cap: NO_FRAME,
            lights: [NO_LIGHT; MAX_LOCAL_LIGHTS],
            ids: [0; MAX_LOCAL_LIGHTS],
            count: 0,
            shadows: [None; MAX_SHADOWED_LIGHTS],
        }
    }

    /// Forget every light: another level, a cut of the camera. The next
    /// [`pick`](Self::pick) starts at full strength.
    pub fn clear(&mut self) {
        *self = LightPicker {
            margin: self.margin,
            fade: self.fade,
            ..LightPicker::new()
        };
    }

    /// Choose among `sources` for a frame `dt` seconds after the last one, at
    /// most `caps.max_local_lights` lights and `caps.max_shadowed_lights`
    /// shadows. A light no longer offered is gone at once; one that enters
    /// where there was room starts at full strength; one that takes another's
    /// place waits for it to fade out. `dt` of `f32::INFINITY` skips the
    /// fades (a still picture).
    ///
    /// A game that adds lights of its own keeps room for them by lowering
    /// `max_local_lights` in the `caps` it passes (the module docs have it
    /// whole). It may change from frame to frame: lowered, the lights that
    /// matter least fade out, at the end of [`lights`](Self::lights), which is
    /// longer than the new limit until they are gone (a renderer that takes
    /// fewer leaves those out, so lower it a [`fade`](Self::fade) ahead where
    /// that would show); raised, the places it opens are faded into.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn pick(
        &mut self,
        view: &LightView,
        caps: &Caps,
        dt: f32,
        sources: impl Iterator<Item = LightSource>,
    ) {
        let cap = (caps.max_local_lights as usize).min(MAX_LOCAL_LIGHTS);
        let widened = cap > self.cap as usize;
        self.cap = cap as u8;
        // The best `cap`, first the one that ranks highest: (its rank, source,
        // weight).
        let mut best = [((false, 0.0f32), Slot::EMPTY.source, 0.0f32); MAX_LOCAL_LIGHTS];
        let mut n = 0;
        for slot in &mut self.slots {
            slot.seen = false;
        }
        for s in sources {
            let weight = view.weight(&s);
            // (NaN too: a light without a place or a reach.)
            if !(weight > 0.0 && weight.is_finite()) {
                continue;
            }
            let mut rank: Rank = (view.shows(&s), weight);
            let held = self
                .slots
                .iter_mut()
                .find(|h| h.used && h.source.id == s.id);
            if let Some(h) = held {
                h.source = s;
                h.weight = weight;
                h.shows = rank.0;
                h.seen = true;
                if h.on {
                    rank.1 *= self.margin;
                }
            }
            // Equal ones go by id: the order they come in decides nothing.
            let ahead =
                |b: &(Rank, LightSource, f32)| above(b.0, rank) || (b.0 == rank && b.1.id <= s.id);
            let at = best[..n].iter().take_while(|b| ahead(b)).count();
            if at >= cap {
                continue;
            }
            n = (n + 1).min(cap);
            best[at..n].rotate_right(1);
            best[at] = (rank, s, weight);
        }
        let best = &best[..n];
        let step = if self.fade > 0.0 { dt / self.fade } else { 1.0 };
        for slot in self.slots.iter_mut().filter(|s| s.used) {
            slot.on = best.iter().any(|b| b.1.id == slot.source.id);
            if !slot.seen {
                *slot = Slot::EMPTY;
            } else if slot.on {
                slot.level = (slot.level + step).min(1.0);
            } else {
                slot.level -= step;
                // (A NaN `dt` ends the fade too.)
                let lit = slot.level > 0.0;
                if !lit {
                    *slot = Slot {
                        handed: true,
                        ..Slot::EMPTY
                    };
                }
            }
        }
        let mut used = self.slots.iter().filter(|s| s.used).count();
        for &((shows, _), source, weight) in best {
            let slots = &mut self.slots;
            if slots.iter().any(|h| h.used && h.source.id == source.id) {
                continue;
            }
            // No room: the light it takes over from is still fading.
            if used >= cap {
                break;
            }
            // The place a light just left, before one that was empty.
            let free = slots.iter_mut().filter(|h| !h.used);
            let Some(slot) = free.min_by_key(|h| !h.handed) else {
                break;
            };
            used += 1;
            let level = if slot.handed || widened {
                step.min(1.0)
            } else {
                1.0
            };
            *slot = Slot {
                source,
                weight,
                shows,
                level,
                // Its shadow comes in with it, where a map is free.
                shade: -level,
                used: true,
                on: true,
                ..Slot::EMPTY
            };
        }
        // Past a limit just lowered, the ones on their way out go last.
        let over = used > cap;
        let mut n = 0;
        for last in [false, true] {
            for slot in &mut self.slots {
                slot.handed = false;
                if slot.used && last == (over && !slot.on) {
                    let l = slot.source.light;
                    self.lights[n] = LocalLight {
                        intensity: l.intensity * slot.level,
                        ..l
                    };
                    self.ids[n] = slot.source.id;
                    n += 1;
                }
            }
        }
        self.count = n as u8;
        // (No code for it on the consoles: no lamp has a map there.)
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        self.pick_shadows(caps.max_shadowed_lights as usize, step);
    }

    /// The held lights that get a shadow map, by the same rule.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    fn pick_shadows(&mut self, maps: usize, step: f32) {
        let maps = maps.min(MAX_SHADOWED_LIGHTS);
        let mut taken = [false; MAX_LOCAL_LIGHTS];
        for _ in 0..maps {
            let mut top: Option<(Rank, usize)> = None;
            for (i, s) in self.slots.iter().enumerate() {
                let casts = s.source.shadow.strength > 0.0;
                if !s.used || taken[i] || !casts {
                    continue;
                }
                let margin = if s.shaded { self.margin } else { 1.0 };
                let rank = (s.shows, s.weight * margin);
                if top.is_none_or(|(r, _)| above(rank, r)) {
                    top = Some((rank, i));
                }
            }
            if let Some((_, i)) = top {
                taken[i] = true;
            }
        }
        for (s, &want) in self.slots.iter_mut().zip(&taken) {
            s.shaded &= want;
            if s.shaded {
                s.shade = (s.shade + step).min(1.0);
            } else if s.shade > 0.0 {
                s.shade = (s.shade - step).max(0.0);
            }
        }
        let mut busy = self.slots.iter().filter(|s| s.shade > 0.0).count();
        for (s, &want) in self.slots.iter_mut().zip(&taken) {
            if want && !s.shaded && s.shade <= 0.0 && busy < maps {
                // With a light that has just come: at its level.
                s.shade = if s.shade < 0.0 {
                    -s.shade
                } else {
                    step.min(1.0)
                };
                s.shaded = true;
                busy += 1;
            }
            s.shade = s.shade.max(0.0);
        }
        // Like the lights: past a limit just lowered, the ones on their way
        // out go last. A target without maps marks none.
        let over = busy > maps;
        let turn = |last: bool| {
            let slots = self.slots.iter().filter(|s| s.shade > 0.0);
            slots.filter(move |s| last == (over && !s.shaded))
        };
        let mut lit =
            turn(false)
                .chain(turn(true))
                .take(if maps == 0 { 0 } else { MAX_SHADOWED_LIGHTS });
        self.shadows = core::array::from_fn(|_| {
            lit.next().map(|s| {
                let own = s.source.shadow;
                LightShadow {
                    strength: own.strength * s.shade,
                    bias: own.bias,
                    softness: own.softness,
                    near: own.near,
                    ..LightShadow::of(&s.source.light)
                }
            })
        });
    }

    /// The chosen lights, for [`Renderer::set_local_lights`]. A light keeps
    /// its place in the list while it is held (but for the frames after the
    /// limit was lowered: [`pick`](Self::pick)).
    pub fn lights(&self) -> &[LocalLight] {
        &self.lights[..self.count as usize]
    }

    /// The ids of [`lights`](Self::lights), in its order.
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.ids[..self.count as usize].iter().copied()
    }

    /// Their shadows, for [`Renderer::set_light_shadows`].
    pub fn shadows(&self) -> impl Iterator<Item = LightShadow> + '_ {
        self.shadows.iter().flatten().copied()
    }

    /// Hand the lights and their shadows to `r`, for the draws that follow, in
    /// place of any it held: a game with lights of its own hands over both
    /// lists itself (the module docs show how).
    pub fn apply(&self, r: &mut dyn Renderer) {
        r.set_local_lights(self.lights());
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            let none = LightShadow::of(&NO_LIGHT);
            let mut marks = [none; MAX_SHADOWED_LIGHTS];
            let mut n = 0;
            for (m, s) in marks.iter_mut().zip(self.shadows()) {
                *m = s;
                n += 1;
            }
            r.set_light_shadows(&marks[..n]);
        }
    }
}
