//! Scene data for games, in two interchangeable forms:
//!
//! - **Exported code** (`cargo xtask scene export`, the editor's *Export to
//!   game code*): a `static` slice of flattened [`SceneNode`]s plus the
//!   camera, light and clear color as consts — compile-time checked.
//! - **Baked blob** (`[scenes.*]` in the manifest → `TSCN`, read by
//!   [`BakedScene`]): the same nodes loaded at runtime through
//!   `Platform::blob` — data-driven levels with no rebuild.
//!
//! Pure data, `no_std`, zero allocation: editor-made levels run on PC, N64
//! and 3DS through the same code.
//!
//! ```ignore
//! mod level { include!("level_gen.rs"); }
//! trino_core::scene::draw_nodes(renderer, level::NODES, &Mat34::IDENTITY, t);
//! let spawn = trino_core::scene::find(level::NODES, "spawn").unwrap().position();
//! ```

use crate::audio::{SoundId, SoundSource};
use crate::door::DoorDef;
use crate::impostor::Impostor;
use crate::liquid::LiquidSurface;
use crate::math::{Color, Vec3};
use crate::math3d::Mat34;
use crate::physics::{Aabb, Character, Collider, Shape, Solid};
use crate::render::{
    AnimRef, ClipId, Material, ModelId, ModelParams, Renderer, Shading, SubmeshSurface,
};
use crate::render3d::{Camera3, Fog, Light};
use crate::shadow::{ShadowCast, ShadowPlane, ShadowSettings, ShadowTier};
use crate::surface::EmissiveStrength;
use crate::vis::{CellEnv, VisFlags, VisVolume};

/// An entity's tags: a static list (exported code) or a packed,
/// `\n`-separated string borrowed from a baked scene blob.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tags {
    List(&'static [&'static str]),
    Packed(&'static str),
}

impl Tags {
    pub const NONE: Tags = Tags::List(&[]);

    pub fn contains(&self, tag: &str) -> bool {
        match self {
            Tags::List(l) => l.contains(&tag),
            Tags::Packed(p) => p.split('\n').any(|t| !t.is_empty() && t == tag),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &'static str> {
        let (list, packed) = match *self {
            Tags::List(l) => (l, ""),
            Tags::Packed(p) => (&[][..], p),
        };
        list.iter()
            .copied()
            .chain(packed.split('\n').filter(|t| !t.is_empty()))
    }

    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }
}

/// One distance level of a model: from `distance` (world units from the
/// camera eye) on, draw `model` instead — `None` draws nothing (culled) —
/// or, with `impostor`, a pre-rendered billboard of it (2 triangles).
/// Fake objects make natural far levels: a 6-sided cone for a tree, a box
/// for a house; an impostor is the farthest step before culling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodLevel {
    pub distance: f32,
    pub model: Option<ModelId>,
    /// Draw this impostor instead of a mesh (wins over `model`).
    pub impostor: Option<Impostor>,
}

impl LodLevel {
    /// A mesh level (`None` = culled).
    pub const fn model(distance: f32, model: Option<ModelId>) -> LodLevel {
        LodLevel {
            distance,
            model,
            impostor: None,
        }
    }

    /// An impostor level.
    pub const fn impostor(distance: f32, impostor: Impostor) -> LodLevel {
        LodLevel {
            distance,
            model: None,
            impostor: Some(impostor),
        }
    }

    /// What it draws.
    pub fn pick(&self) -> LodPick {
        match (self.impostor, self.model) {
            (Some(imp), _) => LodPick::Impostor(imp),
            (None, Some(m)) => LodPick::Model(m),
            (None, None) => LodPick::None,
        }
    }
}

/// What a LOD chain picked for one distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LodPick {
    Model(ModelId),
    Impostor(Impostor),
    /// Nothing to draw.
    None,
}

impl LodPick {
    /// The mesh, when the pick is one.
    pub fn model(self) -> Option<ModelId> {
        match self {
            LodPick::Model(m) => Some(m),
            _ => None,
        }
    }

    /// Draw the pick for an object placed by `matrix` (the impostor's view
    /// comes from `eye`): a mesh with `params`, or a billboard tinted by
    /// `params.tint`.
    pub fn draw(
        self,
        renderer: &mut dyn Renderer,
        matrix: &Mat34,
        params: &ModelParams,
        eye: Vec3,
    ) {
        match self {
            LodPick::Model(m) => renderer.draw_model_matrix(m, matrix, Material::VertexLit, params),
            LodPick::Impostor(imp) => imp.draw(renderer, matrix, eye, params.tint),
            LodPick::None => {}
        }
    }
}

/// Bytes of one baked LOD record (TSCN v2): `f32 distance, u32 model`
/// (0 = none), then the impostor — `u32 sprite` (0 = not an impostor),
/// `u8 views, u8 cols, u16 tile, f32 size, f32*3 center`.
pub const LOD_RECORD_BYTES: usize = 32;

/// A node's LOD levels, sorted by distance: a static list (exported code)
/// or [`LOD_RECORD_BYTES`]-byte little-endian records borrowed from a baked
/// scene blob.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lods {
    List(&'static [LodLevel]),
    /// (v27, ADR 0132: a **negative** distance is a level of `lod: Auto`,
    /// its reach where an impostor has its size. Zero there before.)
    Packed(&'static [u8]),
    /// A chain of `lod: Auto` in exported code: each level with its reach
    /// ([`Lods::reach`]), 0 for a distance written by hand (the cull).
    Auto(&'static [(LodLevel, f32)]),
}

/// The picture the distances of `lod: Auto` are worked out for: its lines
/// (the vertical field of view is 60 degrees). [`lod_view`] is any other
/// picture beside it.
pub const LOD_LINES: f32 = 1080.0;

/// How near a level that is drawn is left again, in times its start: a camera
/// that breathes on the border changes level once, not every frame.
pub const LOD_RETURN: f32 = 0.9;

/// Seconds a change of level takes where levels fade ([`LodStates`]).
pub const LOD_FADE_SECONDS: f32 = 0.25;

/// What the distances of `lod: Auto` are multiplied by in a picture of `lines`
/// lines seen under `fov_y` radians: 1 for [`LOD_LINES`] at 60 degrees, half
/// for half the lines, more through a narrow lens. What a backend answers in
/// [`Renderer::lod_view`].
pub fn lod_view(lines: f32, fov_y: f32) -> f32 {
    // (A lens of no angle sees everything near, and no infinity.)
    lod_view_of(crate::render3d::focal_length(fov_y, lines)).min(1e3)
}

/// [`lod_view`] of a picture whose focal length, in pixels, is known
/// ([`crate::TnlContext::focal`]): a console has worked its sine out already.
pub fn lod_view_of(focal: f32) -> f32 {
    const TAN_30: f32 = 0.577_350_26;
    focal * (2.0 * TAN_30 / LOD_LINES)
}

/// Where a level starts: its distance in this picture (`scales` are the
/// renderer's `lod_bias` and `lod_view`; the second moves only a level of
/// `lod: Auto`, one with a `reach`), a tenth nearer once it is `drawn`.
pub fn lod_start(distance: f32, reach: f32, (bias, view): (f32, f32), drawn: bool) -> f32 {
    let mut start = distance * bias;
    if reach > 0.0 {
        start = start * view + reach;
    }
    if drawn {
        start *= LOD_RETURN;
    }
    start
}

impl Lods {
    pub const NONE: Lods = Lods::List(&[]);

    pub fn len(&self) -> usize {
        match self {
            Lods::List(l) => l.len(),
            Lods::Packed(b) => b.len() / LOD_RECORD_BYTES,
            Lods::Auto(l) => l.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, i: usize) -> Option<LodLevel> {
        match self {
            Lods::List(l) => l.get(i).copied(),
            Lods::Auto(l) => l.get(i).map(|(level, _)| *level),
            Lods::Packed(b) => {
                let r = b.get(i * LOD_RECORD_BYTES..(i + 1) * LOD_RECORD_BYTES)?;
                let u = |at: usize| u32::from_le_bytes([r[at], r[at + 1], r[at + 2], r[at + 3]]);
                let f = |at: usize| f32::from_bits(u(at));
                let id = u(4);
                let sprite = u(8);
                Some(LodLevel {
                    // (The sign says whose distance it is: `reach`.)
                    distance: f32::from_bits(u(0) & 0x7FFF_FFFF),
                    model: (id != 0).then_some(ModelId(id)),
                    impostor: (sprite != 0).then(|| Impostor {
                        sprite: crate::render::SpriteId(sprite),
                        views: r[12],
                        cols: r[13],
                        tile: u16::from_le_bytes([r[14], r[15]]),
                        size: f(16),
                        center: Vec3::new(f(20), f(24), f(28)),
                    }),
                })
            }
        }
    }

    /// How far level `i` reaches from the node's origin when it is one that
    /// `lod: Auto` worked out (ADR 0132), 0 for a distance written by hand.
    /// Such a level starts at its distance times [`lod_view`], past the
    /// nearest the object can come to the eye, and never before the level it
    /// follows (an impostor's own numbers might, in a picture of few lines).
    pub fn reach(&self, i: usize) -> f32 {
        match self {
            Lods::List(_) => 0.0,
            Lods::Auto(l) => l.get(i).map_or(0.0, |(_, reach)| *reach),
            Lods::Packed(b) => match b.get(i * LOD_RECORD_BYTES..(i + 1) * LOD_RECORD_BYTES) {
                Some(r) if r[3] & 0x80 != 0 => f32::from_le_bytes([r[16], r[17], r[18], r[19]]),
                _ => 0.0,
            },
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = LodLevel> + '_ {
        (0..self.len()).filter_map(|i| self.get(i))
    }

    /// What to draw at squared distance `dist_sq` from the eye: the last
    /// level whose distance is reached, else `base`. Squared distances
    /// keep `sqrt` (software on consoles) out of the per-node cost.
    pub fn pick(&self, base: Option<ModelId>, dist_sq: f32) -> LodPick {
        self.pick_biased(base, dist_sq, 1.0)
    }

    /// [`pick`](Self::pick) with every level's start distance multiplied by
    /// `bias` ([`crate::QualitySettings::lod_bias`], what
    /// [`crate::Renderer::lod_bias`] reports): above 1 detail stays
    /// farther out. A bias of 1 picks exactly what `pick` does.
    pub fn pick_biased(&self, base: Option<ModelId>, dist_sq: f32, bias: f32) -> LodPick {
        self.walk::<false>(base, dist_sq, (bias, 1.0), 0).0
    }

    /// What to draw and which level it is (0 = `base`, `k` = level `k - 1`),
    /// in a picture `view` times the nominal one ([`crate::Renderer::lod_view`];
    /// only levels of `lod: Auto` move with it). With the level drawn `last`,
    /// one already reached is left only at [`LOD_RETURN`] of its start;
    /// `None` keeps nothing in mind: [`pick_biased`](Self::pick_biased).
    pub fn pick_from(
        &self,
        base: Option<ModelId>,
        dist_sq: f32,
        bias: f32,
        view: f32,
        last: Option<u8>,
    ) -> (LodPick, u8) {
        self.walk::<true>(base, dist_sq, (bias, view), last.unwrap_or(0) as usize)
    }

    /// [`pick_from`](Self::pick_from) with level `last` drawn. Code that never
    /// remembers one (`REMEMBER` false) has nothing of it: the N64's image
    /// pays for what a game calls.
    ///
    /// (Out of line there: every picker shares one copy.)
    #[cfg_attr(target_os = "none", inline(never))]
    fn walk<const REMEMBER: bool>(
        &self,
        base: Option<ModelId>,
        dist_sq: f32,
        scales: (f32, f32),
        last: usize,
    ) -> (LodPick, u8) {
        let mut pick = base.map_or(LodPick::None, LodPick::Model);
        let mut drawn = 0;
        let mut before = 0.0f32;
        for (i, level) in self.iter().enumerate() {
            let reach = self.reach(i);
            let mut start = lod_start(level.distance, reach, scales, REMEMBER && last > i);
            if reach > 0.0 {
                start = start.max(before);
                before = start;
            }
            if dist_sq >= start * start {
                pick = level.pick();
                drawn = (i + 1).min(u8::MAX as usize) as u8;
            } else if reach == 0.0 {
                // (A cull written by hand may come before a level worked out.)
                break;
            }
        }
        (pick, drawn)
    }

    /// What an object `away` from the eye draws this frame, which level that
    /// is, and what it still fades from ([`LodState::step`]; without a state
    /// the distance alone decides). `scales` are the renderer's `lod_bias` and
    /// `lod_view`.
    pub(crate) fn step_at<const REMEMBER: bool>(
        &self,
        base: Option<ModelId>,
        away: Vec3,
        scales: (f32, f32),
        state: Option<&mut LodState>,
        (fades, dt): (bool, f32),
    ) -> (LodPick, u8, Option<LodFrom>) {
        if self.is_empty() {
            return (base.map_or(LodPick::None, LodPick::Model), 0, None);
        }
        let d = away.dot(away);
        match state {
            Some(s) if REMEMBER => s.step(self, base, d, scales, dt, fades),
            _ => {
                let (pick, level) = self.walk::<false>(base, d, scales, 0);
                (pick, level, None)
            }
        }
    }

    /// The mesh [`pick`](Self::pick) chose (`None` for an impostor or a
    /// cull).
    pub fn select(&self, base: Option<ModelId>, dist_sq: f32) -> Option<ModelId> {
        self.pick(base, dist_sq).model()
    }
}

/// What one node drew last, for [`LodStates`]: its level, and the one it
/// still fades from. Four bytes, 0 before the first draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LodState(
    /// Bits 0..4 the level + 1, 4..8 the one before + 1, 8..16 the fade left,
    /// 16..32 whose it is ([`LodState::claim`]).
    u32,
);

/// A change of level on its way: what was drawn before, and how much of the
/// new level is there (0..=255).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodFrom {
    pub pick: LodPick,
    /// Its place in the chain, as [`Lods::pick_from`] counts.
    pub level: u8,
    pub amount: u8,
}

impl LodFrom {
    /// What the draw of the level that goes (`out`), or of the one that comes,
    /// has of the picture.
    pub fn fade(&self, out: bool) -> crate::LodFade {
        crate::LodFade {
            amount: self.amount,
            out,
        }
    }
}

impl LodState {
    /// Nothing drawn yet: the next pick is taken as it is, without a fade.
    pub const NEW: LodState = LodState(0);

    /// The level drawn last, `None` before the first draw.
    pub fn level(self) -> Option<u8> {
        (self.0 as u8 & 15).checked_sub(1)
    }

    /// An [`crate::EntityStore`]'s slot holds the entity of `generation` now:
    /// what another one drew there before is nothing to it.
    pub(crate) fn claim(&mut self, generation: u16) {
        if (self.0 >> 16) as u16 != generation {
            *self = LodState((generation as u32) << 16);
        }
    }

    fn set(&mut self, level: u8, before: u8, left: u8) {
        let whose = self.0 & 0xFFFF_0000;
        // (A chain past 14 levels has no place to be remembered in.)
        let drew = match level > 14 || before > 14 {
            true => 0,
            false => (level + 1) as u32 | ((before + 1) as u32) << 4 | (left as u32) << 8,
        };
        self.0 = whose | drew;
    }

    /// One frame on: what `lods` draws at `dist_sq`, knowing what it drew, and
    /// where `fades` what it still fades from.
    pub fn step(
        &mut self,
        lods: &Lods,
        base: Option<ModelId>,
        dist_sq: f32,
        (bias, view): (f32, f32),
        dt: f32,
        fades: bool,
    ) -> (LodPick, u8, Option<LodFrom>) {
        let (pick, wanted) = lods.pick_from(base, dist_sq, bias, view, self.level());
        let of = |level: u8| match level {
            0 => base.map_or(LodPick::None, LodPick::Model),
            k => lods.get(k as usize - 1).map_or(LodPick::None, |l| l.pick()),
        };
        let (level, from) = self.advance(wanted, dt, fades);
        let from = from.map(|(before, amount)| LodFrom {
            pick: of(before),
            level: before,
            amount,
        });
        let pick = if level == wanted { pick } else { of(level) };
        (pick, level, from)
    }

    /// One frame on, the distance asking for `level`: the level to draw, and
    /// where `fades` the one it still fades from with how much of the new one
    /// is there (0..=255). A third level waits for the change on its way to
    /// end: two are drawn at a time, and dropping one is the jump a fade is
    /// there to hide.
    pub fn advance(&mut self, level: u8, dt: f32, fades: bool) -> (u8, Option<(u8, u8)>) {
        let Some(last) = self.level().filter(|_| LEVELS_FADE && fades) else {
            self.set(level, level, 0);
            return (level, None);
        };
        let before = ((self.0 >> 4) as u8 & 15).saturating_sub(1);
        let left = (self.0 >> 8) as u8;
        let level = match left > 0 && level != before {
            true => last,
            false => level,
        };
        let (before, left) = if level == last {
            // (A frame too short for a step takes one: the fade always ends.)
            let gone = (dt.clamp(0.0, LOD_FADE_SECONDS) * (255.0 / LOD_FADE_SECONDS)) as u8;
            (before, left.saturating_sub(gone.max((dt > 0.0) as u8)))
        } else if left > 0 && level == before {
            // (Turned back half way: it goes on from where it is.)
            (last, 255 - left)
        } else {
            (last, 255)
        };
        self.set(level, before, left);
        let from = left > 0 && before != level;
        (level, from.then_some((before, 255 - left)))
    }
}

/// Whether any renderer of this target fades a change of level: a console's
/// code has none of it.
pub(crate) const LEVELS_FADE: bool = cfg!(not(any(target_os = "none", target_os = "horizon")));

/// What the nodes of a scene drew last, kept by the game beside them (one
/// [`LodState`] per node or per slot of an [`crate::EntityStore`]): with it a
/// level that is drawn is left a tenth nearer than it came
/// ([`LOD_RETURN`]), and on the PC and the Web a change of level is a dissolve
/// of [`LOD_FADE_SECONDS`]. It is the picture's, never the simulation's: keep
/// it out of a hashed state.
///
/// One set per view: a mirror, a second player's half of the screen or an
/// inset camera stands elsewhere and keeps its own. Two that share one set
/// undo each other's level every frame, and each fade runs twice as fast.
///
/// ([`LodStates::none()`] and not an `Option`: a float in an `Option` traps on
/// the N64 once the compiler reads it ahead of the test.)
pub struct LodStates<'a> {
    /// A node past the end has none, and picks each frame on its own.
    pub levels: &'a mut [LodState],
    /// Seconds since the last draw.
    pub dt: f32,
}

impl LodStates<'_> {
    /// Nothing is remembered: the distance alone decides.
    pub const fn none() -> Self {
        LodStates {
            levels: &mut [],
            dt: 0.0,
        }
    }

    /// Whether `renderer` fades them (asked once per call, where one could).
    pub(crate) fn fade(&self, renderer: &mut dyn Renderer) -> (bool, f32) {
        match LEVELS_FADE && !self.levels.is_empty() {
            true => (renderer.set_lod_fade(None), self.dt),
            false => (false, 0.0),
        }
    }
}

/// What [`draw_nodes_opts`] may be told beside the nodes.
pub struct NodeOpts<'a> {
    /// The player's accessibility settings ([`draw_nodes_with`]).
    pub access: &'a NodeAccess<'a>,
    /// What each node drew last.
    pub lod: LodStates<'a>,
    /// The maps of the materials ([`draw_nodes_surfaced`]).
    pub sets: crate::SurfaceSets<'a>,
}

impl NodeOpts<'_> {
    /// What [`draw_nodes_in`] draws.
    pub const fn none() -> Self {
        NodeOpts {
            access: &NodeAccess::NONE,
            lod: LodStates::none(),
            sets: crate::SurfaceSets::NONE,
        }
    }
}

/// One flattened entity (prefabs expanded, world matrix precomputed).
#[derive(Clone, Copy, Debug)]
pub struct SceneNode {
    /// `/`-joined name path (`house/door`).
    pub name: &'static str,
    pub tags: Tags,
    pub matrix: Mat34,
    /// None = marker (spawn points, triggers, waypoints).
    pub model: Option<ModelId>,
    pub params: ModelParams,
    /// Clip to loop and its playback speed.
    pub anim: Option<(ClipId, f32)>,
    /// Collision shape (local to `matrix`); see [`crate::physics`].
    pub collider: Option<Collider>,
    /// Distance levels replacing `model` far from the camera.
    pub lod: Lods,
    /// Positional looping sound (see [`crate::audio::Ambience`]).
    pub sound: Option<SoundSource>,
    /// Interior cell this node belongs to ([`crate::vis::NO_CELL`] = none:
    /// drawn regardless of portal visibility).
    pub cell: u8,
    /// Cell or portal volume (see [`crate::vis`]).
    pub vis: Option<VisVolume>,
    /// A halo around it ([`crate::post::Glow`], issue #64): the consoles'
    /// bloom, drawn by [`draw_nodes`] where its mode says.
    pub glow: Option<crate::post::Glow>,
    /// A character's body (spawn point of a player or an NPC, issue #66):
    /// [`Character::config`] makes its controller.
    pub character: Option<Character>,
    /// Its accessibility block (issue #96), `None` for most nodes: the
    /// semantic colors of its model's slots ([`Self::semantic`]) and its
    /// high-contrast outline ([`Self::outline`]), as the [`NODE_ACCESS_BYTES`]
    /// bytes of a TSCN v8 node (`node_access` builds them for exported
    /// code). A reference, so a node pays 4 bytes for it on the consoles
    /// (an `EntityStore` pays them per slot: the N64 base tier's heap
    /// noticed the 44 a decoded copy cost).
    pub access: Option<&'static [u8; NODE_ACCESS_BYTES]>,
    /// One surface per submesh of its model (issue #177, ADR 0059), `None`
    /// for most nodes: the materials of a model with several
    /// ([`Self::submesh_surfaces`]; [`node_surfaces`] builds the block for
    /// exported code). A reference for the reason `access` is one.
    ///
    /// Or the stylized liquid the whole model is ([`Self::liquid`],
    /// [`node_liquid`], ADR 0073): `params` is then its plain form
    /// ([`LiquidSurface::flat`]), what the targets without liquids draw.
    pub surfaces: Option<&'static [u8; NODE_SURFACES_BYTES]>,
    /// The light it carries (issue #176, ADR 0088): 1 + its index in the
    /// scene's lights (the exported `LIGHTS`, [`BakedScene::lights`]), 0 for
    /// most nodes ([`crate::SceneLights::of`]).
    pub light: u16,
    /// A painted instance's mask (issue #372, ADR 0128): the blob the host
    /// uploaded, drawn over `model` by every draw of the node on the PC and
    /// the Web. The consoles' painted instance is a model of its own, so
    /// their nodes have no such field. (Blob ids are hashes, never 0.)
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub mask: Option<core::num::NonZeroU32>,
}

/// Bytes of one submesh's surface in a [`SceneNode::surfaces`] block:
/// `u8` flags (bits 0-1 shading: 0 Gouraud, 1 flat, 2 unlit; bit 2 double
/// sided; bit 3 has a texture; bit 4 has a detail layer; bit 5 additive),
/// `u8` gloss, `u8` filter (0 default, 1 point, 2 bilinear), `u8` detail
/// scale, tint `rgba`, emissive `rgba`, `u32` texture, `u32` detail sprite.
///
/// The surface's metal and emissive strength (issue #186, ADR 0065) sit in
/// bits that were always the same: the metal's high four bits over the
/// filter's, its low four over the detail scale's, and the emissive's unused
/// alpha is 255 less the strength's [`strength_code`]. A block without them
/// has the bytes it had; a blob with them is a v13 one
/// ([`TSCN_MATERIAL_VERSION`]), which a reader that knows only the old bits
/// refuses.
///
/// A surface with maps (issue #365, ADR 0121) is named, not held: bit 2 of
/// the filter's byte says that the detail's id is 1 + a place in the scene's
/// table of sets ([`crate::SurfaceSets`]) instead, and the detail layer, if the
/// material has one, is in the set. Those blobs are v23 ones
/// ([`TSCN_SURFACE_VERSION`]).
pub const SURFACE_RECORD_BYTES: usize = 20;

/// The bit of a surface record's filter byte that says it names a set.
const RECORD_SET: u8 = 4;

/// Bytes of a node's surfaces block ([`SceneNode::surfaces`], TSCN v12): the
/// number of surfaces (`u8`, 1 to [`crate::MAX_SUBMESHES`]), three reserved
/// bytes, then that many [`SURFACE_RECORD_BYTES`] records (the rest zero).
pub const NODE_SURFACES_BYTES: usize = 4 + crate::MAX_SUBMESHES * SURFACE_RECORD_BYTES;

/// An emissive strength as the byte a baked scene stores: 0 for
/// [`EmissiveStrength::ONE`], what the bytes held before there was one.
/// Its own inverse ([`strength_of`]).
pub const fn strength_code(s: EmissiveStrength) -> u8 {
    s.0 ^ EmissiveStrength::ONE.0
}

/// The strength [`strength_code`] stored.
pub const fn strength_of(code: u8) -> EmissiveStrength {
    EmissiveStrength(code ^ EmissiveStrength::ONE.0)
}

/// A node's surfaces block from one surface per submesh (`const`: exported
/// scenes build it in their statics). More than [`crate::MAX_SUBMESHES`]
/// surfaces are cut (the bake refuses such a model).
pub const fn node_surfaces(surfaces: &[SubmeshSurface]) -> [u8; NODE_SURFACES_BYTES] {
    let mut b = [0u8; NODE_SURFACES_BYTES];
    let n = if surfaces.len() > crate::MAX_SUBMESHES {
        crate::MAX_SUBMESHES
    } else {
        surfaces.len()
    };
    b[0] = n as u8;
    let mut i = 0;
    while i < n {
        let s = &surfaces[i];
        let at = 4 + i * SURFACE_RECORD_BYTES;
        let shading = match s.shading {
            Shading::Gouraud => 0,
            Shading::Flat => 1,
            Shading::Unlit => 2,
        };
        b[at] = shading
            | (s.double_sided as u8) << 2
            | (s.texture.is_some() as u8) << 3
            | (s.detail.is_some() as u8) << 4
            | (matches!(s.blend, crate::render::Blend::Add) as u8) << 5
            | (s.flags.0 & 3) << 6;
        b[at + 1] = s.gloss;
        b[at + 2] = match s.filter {
            crate::render::TexFilter::Default => 0,
            crate::render::TexFilter::Point => 1,
            crate::render::TexFilter::Bilinear => 2,
        } | (s.metal & 0xF0);
        let (detail, scale) = match s.detail {
            Some(d) => (d.sprite.0, d.scale_log2),
            None => (0, 0),
        };
        b[at + 3] = (scale & 0x0F) | s.metal << 4;
        let tex = match s.texture {
            Some(t) => t.0,
            None => 0,
        };
        let words = [
            u32::from_le_bytes([s.tint.r, s.tint.g, s.tint.b, s.tint.a]),
            u32::from_le_bytes([
                s.emissive.r,
                s.emissive.g,
                s.emissive.b,
                255 - strength_code(s.emissive_strength),
            ]),
            tex,
            detail,
        ];
        let mut w = 0;
        while w < 4 {
            let le = words[w].to_le_bytes();
            let mut k = 0;
            while k < 4 {
                b[at + 4 + w * 4 + k] = le[k];
                k += 1;
            }
            w += 1;
        }
        i += 1;
    }
    b
}

/// [`node_surfaces`] whose submesh `i` is drawn with the surface in place
/// `sets[i] - 1` of the scene's table ([`crate::SurfaceSets`]; 0 or past the
/// list's end: none). That surface's detail layer is the set's
/// ([`crate::Surface::detail`]): a record has room for one of the two.
pub const fn node_surfaces_with_sets(
    surfaces: &[SubmeshSurface],
    sets: &[u16],
) -> [u8; NODE_SURFACES_BYTES] {
    let mut b = node_surfaces(surfaces);
    let mut i = 0;
    while i < b[0] as usize && i < sets.len() {
        if sets[i] != 0 {
            let at = 4 + i * SURFACE_RECORD_BYTES;
            b[at] &= !16;
            b[at + 2] |= RECORD_SET;
            b[at + 3] &= 0xF0;
            let id = (sets[i] as u32).to_le_bytes();
            let mut k = 0;
            while k < 4 {
                b[at + 16 + k] = id[k];
                k += 1;
            }
        }
        i += 1;
    }
    b
}

/// The first byte of a block that holds a liquid: no count of surfaces.
const LIQUID_BLOCK: u8 = 0xFF;

/// The first byte of a block that holds a whole-model alpha cutoff (ADR 0085
/// §6): `b[1]` is the first kept alpha (`0..=255`, [`crate::surface::alpha_cutoff_byte`]),
/// the rest zero. No count of surfaces; `ModelParams`, `SceneNode` and
/// `Entity` keep their sizes unchanged on every target.
const CUTOFF_BLOCK: u8 = 0xFE;
/// The first byte of a block that holds a toon surface (`ToonSurface`): no
/// count of surfaces. After its bytes, whether the material has an alpha cutoff
/// too and which (TSCN v21, ADR 0115).
const TOON_BLOCK: u8 = 0xFD;
/// The first byte of a block that names the surface with maps of a whole
/// model (TSCN v23, issue #365, ADR 0121): no count of surfaces. Then an alpha
/// cutoff as [`node_surfaces_with_cutoff`] has it, zero, and the name (`u32`),
/// the rest zero.
const MAPS_BLOCK: u8 = 0xFC;

const _: () = assert!(1 + crate::liquid::LIQUID_SURFACE_BYTES == NODE_SURFACES_BYTES);
const _: () = assert!(1 + crate::toon::TOON_BYTES + 2 <= NODE_SURFACES_BYTES);

/// A node's surfaces block for a whole-model alpha cutoff (`const`: exported
/// scenes build it in their statics, ADR 0085 §6).
pub const fn node_cutoff(cutoff: u8) -> [u8; NODE_SURFACES_BYTES] {
    let mut b = [0u8; NODE_SURFACES_BYTES];
    b[0] = CUTOFF_BLOCK;
    b[1] = cutoff;
    b
}

/// [`node_surfaces`] together with a whole-model alpha cutoff (`b[1] = 1`,
/// `b[2] = cutoff`; ADR 0085 §6).
pub const fn node_surfaces_with_cutoff(
    surfaces: &[SubmeshSurface],
    cutoff: u8,
) -> [u8; NODE_SURFACES_BYTES] {
    let mut b = node_surfaces(surfaces);
    if b[0] != 0 {
        b[1] = 1;
        b[2] = cutoff;
    }
    b
}

/// A node's surfaces block from the liquid its model is (`const`: exported
/// scenes build it in their statics): [`LIQUID_BLOCK`], then
/// [`LiquidSurface::pack`], which fills it.
pub const fn node_liquid(surface: &LiquidSurface) -> [u8; NODE_SURFACES_BYTES] {
    let mut b = [0u8; NODE_SURFACES_BYTES];
    b[0] = LIQUID_BLOCK;
    let packed = surface.pack();
    let mut i = 0;
    while i < packed.len() {
        b[1 + i] = packed[i];
        i += 1;
    }
    b
}

/// A node's surfaces block from the toon surface its model carries (`const`:
/// exported scenes build it in their statics): [`TOON_BLOCK`], then
/// [`ToonSurface::pack`](crate::ToonSurface::pack).
pub const fn node_toon(
    surface: &crate::ToonSurface,
    cutoff: Option<u8>,
) -> [u8; NODE_SURFACES_BYTES] {
    let mut b = [0u8; NODE_SURFACES_BYTES];
    b[0] = TOON_BLOCK;
    let packed = surface.pack();
    let mut i = 0;
    while i < packed.len() {
        b[1 + i] = packed[i];
        i += 1;
    }
    if let Some(c) = cutoff {
        b[1 + packed.len()] = 1;
        b[2 + packed.len()] = c;
    }
    b
}

/// A node's surfaces block for a model drawn whole with the surface in place
/// `set - 1` of the scene's table ([`crate::SurfaceSets`]): its detail layer
/// stays the node's ([`ModelParams::detail`]).
pub const fn node_surface(set: u16, cutoff: Option<u8>) -> [u8; NODE_SURFACES_BYTES] {
    let mut b = [0u8; NODE_SURFACES_BYTES];
    b[0] = MAPS_BLOCK;
    if let Some(c) = cutoff {
        b[1] = 1;
        b[2] = c;
    }
    let id = set.to_le_bytes();
    b[4] = id[0];
    b[5] = id[1];
    b
}

/// Whether a draw has what a v13 scene is written for: an emissive strength
/// or a metal ([`TSCN_MATERIAL_VERSION`]).
pub fn has_material(strength: EmissiveStrength, metal: u8) -> bool {
    strength != EmissiveStrength::ONE || metal != 0
}

/// How many surfaces a block holds (`None` for a block that says none, or
/// more than a model can have).
fn block_len(block: &[u8; NODE_SURFACES_BYTES]) -> Option<usize> {
    let n = block[0] as usize;
    (1..=crate::MAX_SUBMESHES).contains(&n).then_some(n)
}

/// A node's surfaces decoded: one per submesh of its model.
#[derive(Clone, Copy, Debug)]
pub struct SubmeshSurfaces {
    list: [SubmeshSurface; crate::MAX_SUBMESHES],
    /// 1 + the place of each one's maps in the scene's table, 0 = none. (The
    /// consoles' scenes hold none.)
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    sets: [u16; crate::MAX_SUBMESHES],
    len: usize,
}

impl SubmeshSurfaces {
    /// The surfaces of `block` (an empty list for a damaged one).
    pub fn decode(block: &[u8; NODE_SURFACES_BYTES]) -> Self {
        let mut out = SubmeshSurfaces {
            list: [SubmeshSurface::of(&ModelParams::DEFAULT); crate::MAX_SUBMESHES],
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            sets: [0; crate::MAX_SUBMESHES],
            len: 0,
        };
        let Some(n) = block_len(block) else {
            return out;
        };
        for (i, slot) in out.list.iter_mut().enumerate().take(n) {
            let at = 4 + i * SURFACE_RECORD_BYTES;
            let flags = block[at];
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            if block[at + 2] & RECORD_SET != 0 {
                out.sets[i] = rd_u32(block, at + 16) as u16;
            }
            *slot = SubmeshSurface {
                tint: rd_rgba(block, at + 4),
                emissive: Color {
                    a: 255,
                    ..rd_rgba(block, at + 8)
                },
                emissive_strength: strength_of(255 - block[at + 11]),
                metal: (block[at + 2] & 0xF0) | block[at + 3] >> 4,
                flags: crate::DrawFlags(flags >> 6),
                shading: match flags & 3 {
                    1 => Shading::Flat,
                    2 => Shading::Unlit,
                    _ => Shading::Gouraud,
                },
                double_sided: flags & 4 != 0,
                texture: (flags & 8 != 0).then(|| crate::render::SpriteId(rd_u32(block, at + 12))),
                gloss: block[at + 1],
                filter: match block[at + 2] & 3 {
                    1 => crate::render::TexFilter::Point,
                    2 => crate::render::TexFilter::Bilinear,
                    _ => crate::render::TexFilter::Default,
                },
                detail: (flags & 16 != 0).then(|| {
                    crate::render::DetailTexture::new(
                        crate::render::SpriteId(rd_u32(block, at + 16)),
                        block[at + 3] & 0x0F,
                    )
                }),
                blend: if flags & 32 != 0 {
                    crate::render::Blend::Add
                } else {
                    crate::render::Blend::Alpha
                },
                layers: crate::layers::LayersId::NONE,
            };
        }
        out.len = n;
        out
    }

    /// The place in the scene's table of submesh `i`'s surface with maps
    /// ([`crate::SurfaceSets::get`]), `None` when its material has none.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn set(&self, i: usize) -> Option<usize> {
        let set = self.as_slice().get(i).map(|_| self.sets[i])?;
        (set as usize).checked_sub(1)
    }

    /// Ask `renderer` for the surfaces these name in `sets`
    /// ([`Renderer::surface`]), so that [`as_slice`](Self::as_slice) draws
    /// with them. One that is not in `sets` is [`crate::LayersId::UNNAMED`].
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn intern(&mut self, renderer: &mut dyn Renderer, sets: crate::SurfaceSets<'_>) {
        for i in 0..self.len {
            let Some(place) = self.set(i) else {
                continue;
            };
            if let Some(set) = sets.get(place) {
                self.list[i].layers = renderer.surface(&set);
                self.list[i].detail = set.detail;
            } else {
                self.list[i].layers = crate::LayersId::UNNAMED;
            }
        }
    }

    /// The surfaces, submesh 0 first.
    pub fn as_slice(&self) -> &[SubmeshSurface] {
        &self.list[..self.len]
    }
}

/// Bytes of a node's accessibility block ([`SceneNode::access`], TSCN v8):
/// `u32 × 4` semantic slot ids (0 = none), the palette `rgba × 4` (unused
/// in exported code: `params.palette` has it), the outline's color `rgba`,
/// center `f32 × 3`, radius `f32` (0 = no outline) and pixels `f32`.
pub const NODE_ACCESS_BYTES: usize = 56;

/// A node's accessibility block from its semantic slot ids and outline
/// (`const`: exported scenes build it in their statics).
pub const fn node_access(
    semantic: [u32; 4],
    outline: Option<NodeOutline>,
) -> [u8; NODE_ACCESS_BYTES] {
    let mut b = [0u8; NODE_ACCESS_BYTES];
    let mut i = 0;
    while i < 4 {
        let v = semantic[i].to_le_bytes();
        let mut k = 0;
        while k < 4 {
            b[i * 4 + k] = v[k];
            k += 1;
        }
        i += 1;
    }
    if let Some(o) = outline {
        b[32] = o.color.r;
        b[33] = o.color.g;
        b[34] = o.color.b;
        b[35] = o.color.a;
        let f = [o.center.x, o.center.y, o.center.z, o.radius, o.pixels];
        let mut j = 0;
        while j < 5 {
            let v = f[j].to_bits().to_le_bytes();
            let mut k = 0;
            while k < 4 {
                b[36 + j * 4 + k] = v[k];
                k += 1;
            }
            j += 1;
        }
    }
    b
}

/// A node's high-contrast outline ([`crate::access::Outline`], issue #96):
/// its color and width, and the model's bounding sphere in the node's own
/// space (the tools fill it from the model's bounds unless a radius was
/// authored).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct NodeOutline {
    pub color: Color,
    pub center: Vec3,
    pub radius: f32,
    /// The ring's width at the sphere's depth, in a 240-line picture's
    /// pixels ([`crate::access::Outline::pixels`]).
    pub pixels: f32,
}

impl NodeOutline {
    /// The outline of the node drawn at world matrix `m`: the sphere moved
    /// with it, its radius scaled by the matrix's largest axis.
    pub fn at(&self, m: &Mat34) -> crate::access::Outline {
        crate::access::Outline::new(
            self.color,
            m.transform_point(self.center),
            self.radius * m.max_scale(),
        )
        .with_pixels(self.pixels)
    }
}

/// What the player's accessibility settings change in a scene's drawing
/// (issue #96): semantic slot colors by color-vision mode, outlines in high
/// contrast. [`NodeAccess::NONE`] draws exactly what [`draw_nodes_in`]
/// always drew.
#[derive(Clone, Copy)]
pub struct NodeAccess<'a> {
    /// The project's semantic colors (`access/data`); without them a
    /// semantic slot keeps its base color.
    pub data: Option<&'a crate::access::AccessData<'a>>,
    pub cvd: crate::access::CvdMode,
    pub high_contrast: bool,
    /// The camera an outline is pushed back from: no camera, no outlines.
    pub camera: Option<&'a Camera3>,
}

impl NodeAccess<'_> {
    pub const NONE: NodeAccess<'static> = NodeAccess {
        data: None,
        cvd: crate::access::CvdMode::Off,
        high_contrast: false,
        camera: None,
    };
}

impl<'a> NodeAccess<'a> {
    /// The player's `settings`, the project's colors and the frame's
    /// camera.
    pub fn new(
        data: Option<&'a crate::access::AccessData<'a>>,
        settings: &crate::access::AccessSettings,
        camera: Option<&'a Camera3>,
    ) -> NodeAccess<'a> {
        NodeAccess {
            data,
            cvd: settings.cvd,
            high_contrast: settings.high_contrast,
            camera,
        }
    }
}

/// `params` with the semantic slots of `semantic` (ids, 0 = keep) taken
/// from `data` in `mode` (issue #96). Unchanged when no slot is semantic;
/// a name `data` lacks keeps the slot's color in `params.palette` (its
/// base).
pub fn semantic_params(
    params: &ModelParams,
    semantic: &[u32; 4],
    data: Option<&crate::access::AccessData<'_>>,
    mode: crate::access::CvdMode,
) -> ModelParams {
    if *semantic == [0; 4] {
        return *params;
    }
    let mut palette = params.palette.unwrap_or([Color::WHITE; 4]);
    if let Some(data) = data {
        for (c, &id) in palette.iter_mut().zip(semantic) {
            if id != 0
                && let Some(v) = data.color_id(id, mode)
            {
                *c = v;
            }
        }
    }
    ModelParams {
        palette: Some(palette),
        ..*params
    }
}

impl SceneNode {
    /// The semantic color ids of its model's slots 1..=4 (issue #96): the
    /// `asset_id` of a `palettes.ron` name, 0 = that slot keeps
    /// `params.palette`'s color. `params.palette` holds each name's base
    /// color, so a game without the access data draws those;
    /// [`draw_nodes_with`] swaps them by the player's color-vision mode.
    pub fn semantic(&self) -> [u32; 4] {
        match self.access {
            Some(b) => [0, 4, 8, 12].map(|o| rd_u32(b, o)),
            None => [0; 4],
        }
    }

    /// Its high-contrast outline (issue #96), drawn by [`draw_nodes_with`]
    /// while the player's settings ask for high contrast.
    pub fn outline(&self) -> Option<NodeOutline> {
        let b = self.access?;
        let radius = rd_f32(b, 48);
        (radius > 0.0).then(|| NodeOutline {
            color: rd_rgba(b, 32),
            center: rd_vec3(b, 36),
            radius,
            pixels: rd_f32(b, 52),
        })
    }

    /// The card over a doorway (`stand_in`, ADR 0133): the game's to show
    /// while its door waits, so no draw path shows it by itself.
    pub fn is_stand_in(&self) -> bool {
        matches!(self.vis, Some(VisVolume::Opening { flags, .. }) if flags.has(VisFlags::STAND_IN))
    }

    /// Its surface per submesh (issue #177, ADR 0059), `None` for a node
    /// that draws its model with `params` alone: what [`draw_nodes_with`]
    /// hands [`Renderer::draw_model_submeshes`].
    pub fn submesh_surfaces(&self) -> Option<SubmeshSurfaces> {
        self.surfaces
            .filter(|b| !matches!(b[0], LIQUID_BLOCK | CUTOFF_BLOCK | TOON_BLOCK | MAPS_BLOCK))
            .map(SubmeshSurfaces::decode)
    }

    /// Its whole-model alpha cutoff as the stored first-kept alpha byte
    /// (`0..=255`, ADR 0085 §6), `None` when the node's material sets none.
    pub fn alpha_cutoff_byte(&self) -> Option<u8> {
        let block = self.surfaces?;
        if block[0] == CUTOFF_BLOCK {
            Some(block[1])
        } else if block[0] == TOON_BLOCK {
            let cut = &block[1 + crate::toon::TOON_BYTES..];
            (cut[0] != 0).then_some(cut[1])
        } else if (block[0] == MAPS_BLOCK || block_len(block).is_some()) && block[1] != 0 {
            Some(block[2])
        } else {
            None
        }
    }

    /// Its whole-model alpha cutoff (`0.0..=1.0`) for
    /// [`Renderer::set_alpha_cutoff`] (ADR 0085 §6).
    pub fn alpha_cutoff(&self) -> Option<f32> {
        self.alpha_cutoff_byte()
            .map(crate::surface::alpha_cutoff_f32)
    }

    /// The stylized liquid its model is (ADR 0073), `None` for the rest:
    /// what [`draw_nodes_with`] draws it as where the target can. A game
    /// that draws the node itself asks once and keeps the result:
    /// `node.liquid().map(|l| l.over(renderer, &node.params))`.
    pub fn liquid(&self) -> Option<LiquidSurface> {
        let block = self.surfaces.filter(|b| b[0] == LIQUID_BLOCK)?;
        let packed = block[1..].first_chunk()?;
        Some(LiquidSurface::unpack(packed))
    }

    /// The surface with maps its whole model is drawn with, out of its
    /// scene's `sets` (issue #365, ADR 0121). `None` without one, or with one
    /// per submesh ([`SubmeshSurfaces::set`]). What a game that draws the node
    /// itself, or keeps it as an [`Entity`](crate::Entity), asks once:
    /// `node.surface(sets).map(|s| s.over(renderer, &node.params))`.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn surface(&self, sets: crate::SurfaceSets<'_>) -> Option<crate::Surface> {
        sets.get(self.surface_name()?.checked_sub(1)?)
    }

    /// 1 + the place of its whole model's surface in the scene's table.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub(crate) fn surface_name(&self) -> Option<usize> {
        let block = self.surfaces.filter(|b| b[0] == MAPS_BLOCK)?;
        Some(rd_u32(block, 4) as usize)
    }

    /// The stylized toon surface its model carries (ADR 0115), `None` for the
    /// rest: what [`draw_nodes_with`] interns and applies where `Caps::toon`
    /// is true.
    pub fn toon(&self) -> Option<crate::ToonSurface> {
        let block = self.surfaces.filter(|b| b[0] == TOON_BLOCK)?;
        let packed = block[1..].first_chunk()?;
        Some(crate::ToonSurface::unpack(packed))
    }

    /// World position (the matrix translation).
    pub fn position(&self) -> Vec3 {
        Vec3::new(
            self.matrix.m[0][3],
            self.matrix.m[1][3],
            self.matrix.m[2][3],
        )
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.contains(tag)
    }

    /// World box of the collider, if any.
    pub fn world_aabb(&self) -> Option<Aabb> {
        self.collider.map(|c| c.world_aabb(&self.matrix))
    }

    /// Model to draw seen from `eye` (LOD applied; `None` for an impostor
    /// level too — see [`lod_from`](Self::lod_from)).
    pub fn model_from(&self, eye: Vec3) -> Option<ModelId> {
        self.lod_from(eye).model()
    }

    /// What to draw seen from `eye`: the mesh, an impostor or nothing.
    pub fn lod_from(&self, eye: Vec3) -> LodPick {
        self.lod_from_biased(eye, 1.0)
    }

    /// [`lod_from`](Self::lod_from) with the LOD starts multiplied by `bias`
    /// ([`Lods::pick_biased`]; `renderer.lod_bias()` is the quality's).
    pub fn lod_from_biased(&self, eye: Vec3, bias: f32) -> LodPick {
        if self.lod.is_empty() {
            return self.model.map_or(LodPick::None, LodPick::Model);
        }
        let d = self.position() - eye;
        self.lod.pick_biased(self.model, d.dot(d), bias)
    }
}

// ---------------------------------------------------------------- TSCN ----

/// Baked scene blob ("TSCN", little-endian), written by
/// `trino_scene::bake::to_tscn`:
///
/// ```text
/// magic "TSCN"  u16 version (2)  u16 reserved  u32 node_count
/// environment: clear rgb u8*3 + pad u8, camera eye f32*3 target f32*3
///   fov_y f32 (radians), light dir f32*3 ambient f32 color rgba
///   ambient_color rgba, fog color rgba near f32 far f32,
///   shadows (v5): u8 on, u8 tier_max (0 none, 1 blob, 2 planar, 3 map),
///   u16 map_size, f32 distance, u8 softness, u8 reserved*3, color rgba
///                                                             (= 84 bytes)
/// node_count records of NODE_BYTES:
///   name (u32 offset, u32 len) and tags (u32 offset, u32 len) into the
///   string table — tags are `\n`-separated
///   matrix f32*12 (row-major 3x4)
///   flags u32: bit0 model, bit1 anim, bit2 double_sided, bit3 texture,
///     bit4 sound, bit5 detail layer, bit6 water,
///     bits 8..10 shading
///     (0 gouraud, 1 flat, 2 unlit), bit10 decal, bit11 clamped texture,
///     bit19 texture scroll (all three v14, issue #186), bits 12..14 collider shape (0 none,
///     1 box, 2 sphere, 3 capsule), bit15 collider trigger
///   model u32, tint rgba, emissive rgba, clip u32, speed f32
///   collider a f32 b f32 c f32 (box half xyz / sphere r / capsule r,h)
///   collider offset f32*3, texture u32 (sprite handle),
///   LOD levels (u32 offset, u32 count) into the data table — 32-byte
///   records (`LOD_RECORD_BYTES`: distance, model, impostor), sorted by
///   distance,
///   sound source: u32 sound (flag bit4), f32 radius, f32 volume,
///   visibility: u8 cell (0xFF none), u8 volume kind (0 none, 1 cell,
///   2 portal), u8 portal a, u8 portal b, f32*3 world half extents,
///   surface (v3): u8 gloss, u8 filter (0 default, 1 point, 2 bilinear),
///   u8 detail scale_log2, u8 blend (0 alpha, 1 add: ADR 0043 §2, was
///   reserved, so older files read alpha), u32 detail sprite (flag bit5)
///   water (v4, flag bit6): f32 flow_speed x y, f32 detail_flow x y,
///   f32 wave_amplitude, f32 wave_frequency, f32 ripple_responsiveness;
///   without water and with flag bit19 the first word is the texture
///   scroll instead: i16 u, i16 v (`UvScroll`)
///   shadow (v5): u8 cast (0 none, 1 blob, 2 mesh, 3 auto), u8 receiver,
///   u8 emissive strength ([`strength_code`]) and u8 metal (v13, issue #186;
///   both were reserved, so older files read 1 and 0), f32 blob radius, receiver top f32*3 center and f32*2
///   half sizes (x, z)
///   glow (v6, flag bit7): u32 sprite, f32 radius, color rgba, u8 mode
///   (0 baked, 1 always), u8 reserved, then u16 the node's light (v16: 1 +
///   its index in the lights section, 0 for none; both were reserved, so
///   older files read 0)
///   physics (v7): u16 collider layer, u8 one_way, u8 ramp direction
///   (`RampDir::code`), u32 mesh blob (shape 5), then the character
///   (flag bit16): f32 radius, f32 height, f32 max_slope_deg,
///   f32 step_height; shapes 4 (ramp: a b c = half extents) and 5 (mesh:
///   a b c = half extents of its local bounds)
///   access (v8, issue #96): u32*4 semantic slot ids (0 = none), the
///   palette rgba*4 (flag bit18; the semantic slots' base colors), then
///   the outline (flag bit17): color rgba, center f32*3, radius f32,
///   pixels f32
/// data table: UTF-8 strings and LOD records, to the end of the blob: UTF-8 bytes to the end of the blob
///   (v9, issue #115) and the physics section the environment's last
///   8 bytes point to (u32 offset into the data table, u32 length; 0 = none):
///   every cell's solids, triggers, mesh colliders and grid
///   (`physics::BakedPhysics`; v10: its header counts the boxes turned
///   about Y and a table of their turns ends it)
/// ```
///
/// [`BakedScene::parse`] validates everything up front (bounds, UTF-8), so
/// node access never fails afterwards.
pub const TSCN_MAGIC: &[u8; 4] = b"TSCN";
/// v2 (October 2026): LOD records grew from 8 to 32 bytes (impostor
/// levels). v3: nodes end with the surface's gloss, texture filter and
/// detail layer (8 bytes). v4: then a water surface (28 bytes, ADR 0015).
/// v5: the environment ends with the shadows (16 bytes) and nodes with
/// what they cast and the receiver they are (28 bytes, ADR 0025). v6:
/// nodes end with their glow (16 bytes, issue #64). v7: then their
/// physics (24 bytes, issue #66): collider layer, one-way, ramps, mesh
/// colliders and the character component. v8: then their semantic slot
/// colors, palette and high-contrast outline (56 bytes, issue #96). v9:
/// the environment ends with where the physics section is (8 bytes,
/// issue #115): every cell's solids and their grid, baked. v10: the
/// section's header counts the boxes turned about Y and a table of their
/// turns follows the section's `u16` table (issue #181, ADR 0035 §20); the
/// layout is otherwise v9's. v9 blobs load (no turned boxes: their boxes
/// keep the bounds they were baked with) and v8 blobs still load (no
/// section: the physics is gathered and gridded at load, as before); older
/// ones are refused: rebake the scene.
///
/// v11 (issue #174, ADR 0053): the environment ends with where the props
/// section is (8 more bytes), the typed game data of the nodes
/// ([`crate::props`]); the rest is v10's. The writer picks the lowest
/// version that holds the scene, so what a scene does not use costs it
/// nothing and its bytes do not change:
///
/// | the scene has | written as |
/// |---|---|
/// | no turned box, no props | v9 ([`TSCN_BASE_VERSION`]), byte for byte as before turned boxes existed |
/// | turned boxes, no props | v10 ([`TSCN_VERSION`]) |
/// | props (with or without turned boxes) | v11 ([`TSCN_PROPS_VERSION`]) |
/// | nodes with a surface per submesh (with or without the rest) | v12 ([`TSCN_SURFACES_VERSION`]) |
/// | an emissive strength or a metal on some draw (with or without the rest) | v13 ([`TSCN_MATERIAL_VERSION`]) |
/// | a decal, a clamped or a scrolling texture on some draw (with or without the rest) | v14 ([`TSCN_TEXTURE_VERSION`]) |
/// | a stylized liquid on some node (with or without the rest) | v15 ([`TSCN_LIQUID_VERSION`]) |
/// | a light on some node (with or without the rest) | v16 ([`TSCN_LIGHTS_VERSION`]) |
/// | several blocks of props on a node, or a disabled one (with or without the rest) | v17 ([`TSCN_BLOCKS_VERSION`]) |
/// | an enumeration, flags, a structure, a reference to a block or a curve in the props (with or without the rest) | v18 ([`TSCN_TYPES_VERSION`]) |
/// | a particle effect or a camera on some node (with or without the rest) | v19 ([`TSCN_TABLES_VERSION`]) |
/// | a material alpha cutoff on some node (with or without the rest) | v20 ([`TSCN_CUTOFF_VERSION`]) |
/// | a toon surface on some node (with or without the rest) | v21 ([`TSCN_TOON_VERSION`]) |
/// | a table in the chunk directory (doors, cell environments) or a flagged cell volume | v22 ([`TSCN_CHUNKS_VERSION`]) |
/// | a surface with maps on some node (with or without the rest) | v23 ([`TSCN_SURFACE_VERSION`]) |
/// | a palette, a fourth or projected slot or a waterline in a set | v24 ([`TSCN_PALETTE_VERSION`]) |
/// | a painted instance, its `PNTM` chunk (with or without the rest) | v25 ([`TSCN_PAINT_VERSION`]) |
/// | plants (with or without the rest but levels of `lod: Auto`, which say v27) | v26 ([`TSCN_FOLIAGE_VERSION`]) |
/// | levels of detail of `lod: Auto` on some node (with or without the rest) | v27 ([`TSCN_LODS_VERSION`]) |
/// | shadows that ask for sun cascades (with or without the rest) | v28 ([`TSCN_CASCADES_VERSION`]) |
/// | a wind (with or without the rest) | v29 ([`TSCN_WIND_VERSION`]) |
///
/// A v11 file with no turned box has a v9-shaped physics section (reserved
/// field 0, no turn table): v11 is v10's layout, not a promise of turns.
///
/// v12 (issue #177, ADR 0059): the environment ends with where the
/// surfaces section is (8 more bytes after the props section's, which a v12
/// blob always has, length 0 when it has no props): for each node that
/// draws a model with submeshes under its own materials, one surface per
/// submesh ([`SceneNode::surfaces`]). The section is `u32 count`, `u32`
/// node index × `count` (ascending), then `count` blocks of
/// [`NODE_SURFACES_BYTES`] ([`node_surfaces`]). Like props, `parse` does not
/// look at it: a damaged pointer or section answers no surfaces, and
/// [`BakedScene::validate_surfaces`] says what is wrong.
///
/// v13 (issue #186, ADR 0065): some draw has an emissive strength or a metal
/// ([`has_material`]). The layout is v12's, both pointers there (length 0
/// for the section the scene has not). The version says that the bytes these
/// fields share with older ones hold them: a v12 reader would take a
/// surface's metal for its filter and detail scale.
///
/// v14 (issue #186, ADR 0066): some draw is a decal, clamps its texture or
/// scrolls it. v13's layout; what is new is flag bits 10, 11 and 19 of a node
/// (a v13 reader takes bit 10 for shading), bits 6 and 7 of a surface's flags
/// and the scroll in a node's first water word.
///
/// Flag bits 20 to 25 (issue #373) have no version: they are zero in every older
/// file, and a reader before them takes them as unset. They hold a draw's
/// [`DrawFlags`](crate::DrawFlags) past `DECAL` and `CLAMP`: no shadow received,
/// blend, order.
///
/// v15 (issue #259, ADR 0073): some node is a stylized liquid. v14's layout;
/// what is new is a block of the surfaces section that holds a liquid
/// ([`node_liquid`]), which a v14 reader would call damaged: the version says
/// what it is instead. Only the PC's and the Web's bakes write it.
///
/// v16 (issue #176, ADR 0088): some node carries a light. The environment ends
/// with where the lights section is (8 more bytes after the surfaces
/// section's): `u32 count`, then `count` records of
/// [`crate::scene_light::SCENE_LIGHT_BYTES`], ascending by node, one per node;
/// and a node names its own in two bytes of its glow that were reserved.
/// `parse` does not look at it either ([`BakedScene::validate_lights`]).
///
/// v17 (issue #325, ADR 0097): some node has several blocks of props, or one
/// that is disabled. v16's layout, the three pointers there (length 0 for the
/// section the scene has not); what is new is an entry of the props section
/// with the node of the one before it, and the top bit of its kind's length,
/// which a v16 reader would call damaged.
///
/// v18 (issue #326, ADR 0098): some block of props has a field of a type from
/// `PropKind::Enum` up. v17's layout: a v17 reader would call the tag damaged.
///
/// v19 (issue #339, ADR 0107): some node carries a particle effect or a camera.
/// The environment ends with where their two sections are (8 bytes each, after
/// the lights section's; length 0 for the one the scene has not): `u32 count`,
/// then `count` records of [`crate::scene_table::SCENE_EFFECT_BYTES`] or
/// [`crate::scene_table::SCENE_CAMERA_BYTES`], ascending by node, one per node.
/// The nodes do not change. `parse` does not look at them
/// ([`BakedScene::validate_tables`]).
///
/// v20 (issue #398, ADR 0085 §6): some node carries a material alpha cutoff
/// in its surfaces block ([`node_cutoff`] or [`node_surfaces_with_cutoff`]).
/// v19's layout; a v19 reader would call the `CUTOFF_BLOCK` tag damaged. Only
/// the PC's and the Web's bakes write it.
///
/// v21 (issue #400, ADR 0115): some node carries a toon surface, alone or with
/// a cutoff, in its surfaces block ([`node_toon`]). v19's layout; only the PC's
/// and the Web's bakes write it.
///
/// v22 (issues #377 and #381, ADR 0133): the scene has a table later versions
/// add to. v19's layout, then 8 bytes at the environment's end: `(u32 offset,
/// u32 length)` of the **chunk directory** in the data table, zero without one.
/// The directory is `u32 count`, then `count` records of 12 bytes (`[u8; 4]`
/// tag, `u32` offset in the data table, `u32` length), ascending by tag
/// ([`BakedScene::chunk`]). `parse` checks the directory and that each chunk
/// lies in the blob; what is in a chunk is checked by whoever reads it (ADR
/// 0053). A chunk starts at any byte, so its reader takes its words bytewise
/// and never casts. A reader ignores a tag it does not know.
///
/// v23 (issue #365, ADR 0121): some node's material has maps
/// ([`crate::Surface`]). The environment ends with v22's pointer (8 bytes,
/// length 0 without a chunk) and where the table of sets is
/// (8 more): `u32 count`, then `count` times
/// [`crate::surface_set::SURFACE_SET_BYTES`] ([`crate::Surface::pack`]), each
/// set once, in the order the nodes first name them. A surface record names
/// one ([`node_surfaces_with_sets`]). Only the PC's and the Web's bakes write
/// it. `parse` does not look at it ([`BakedScene::validate_surface_sets`]).
///
/// v24 (issues #367 and #188, ADR 0123): v23's layout, with a surface set
/// that has a palette, a fourth or projected slot or a waterline.
///
/// v25 (issue #372, ADR 0128): some instance is painted. v23's layout, with
/// the chunk `PNTM`: each painted node and the blob of its mask.
///
/// v26 (issue #374, ADR 0130): the scene has plants. v22's layout with the 8
/// bytes of v23 at the environment's end (zero without that table), and the
/// chunk `FOLI` ([`crate::foliage::foli_ids`]) names the blobs they are in.
/// v27 (issue #376, ADR 0132): some LOD level's distance is negative: one of
/// `lod: Auto`, its start worked out from its error for the nominal picture
/// ([`LOD_LINES`]), with its reach in the word an impostor has its size in
/// ([`Lods::reach`]). v23's layout otherwise, with a table of sets of length 0
/// where no material has maps; an older reader would square the distance and
/// never move it with the picture.
///
/// v28 (issue #379, ADR 0135): the scene's shadows ask for sun cascades.
/// v27's layout, with a chunk [`TSCN_CASCADES_TAG`] of
/// [`TSCN_CASCADES_BYTES`]: `u8` cascades (0: the quality preset's), 3 zeros,
/// `f32` cascade split. [`BakedScene::shadows`] reads it on the PC and the
/// Web; the consoles draw no shadow map and leave it alone.
///
/// v29 (issue #374, ADR 0130 §12): v23's environment, then 12 bytes of the
/// scene's wind at [`TSCN_ENV_WIND_AT`]: its direction as two `i16`, its
/// strength and its gust ([`BakedScene::wind`]).
///
/// Readers take v8 to v29; an older reader refuses what is above its
/// version.
pub const TSCN_VERSION: u16 = 10;
/// The version of a scene with no turned box and no props (see
/// [`TSCN_VERSION`]).
pub const TSCN_BASE_VERSION: u16 = 9;
/// The version of a scene that has props (see [`TSCN_VERSION`]).
pub const TSCN_PROPS_VERSION: u16 = 11;
/// The version of a scene with a surface per submesh on some node (see
/// [`TSCN_VERSION`]).
pub const TSCN_SURFACES_VERSION: u16 = 12;
/// The version of a scene where some draw has an emissive strength or a metal
/// (see [`TSCN_VERSION`]).
pub const TSCN_MATERIAL_VERSION: u16 = 13;
/// The version of a scene where some draw is a decal, clamps its texture or
/// scrolls it (see [`TSCN_VERSION`]).
pub const TSCN_TEXTURE_VERSION: u16 = 14;
/// The version of a scene where some node is a stylized liquid (see
/// [`TSCN_VERSION`]).
pub const TSCN_LIQUID_VERSION: u16 = 15;
/// The version of a scene where some node carries a light (see
/// [`TSCN_VERSION`]).
pub const TSCN_LIGHTS_VERSION: u16 = 16;
/// The version of a scene where some node has several blocks of props, or a
/// disabled one (see [`TSCN_VERSION`]).
pub const TSCN_BLOCKS_VERSION: u16 = 17;
/// The version of a scene whose props have a type from `PropKind::Enum` up
/// (see [`TSCN_VERSION`]).
pub const TSCN_TYPES_VERSION: u16 = 18;
/// The version of a scene where some node carries a particle effect or a
/// camera (see [`TSCN_VERSION`]).
pub const TSCN_TABLES_VERSION: u16 = 19;
/// The version of a scene where some node carries a material alpha cutoff
/// (see [`TSCN_VERSION`]).
pub const TSCN_CUTOFF_VERSION: u16 = 20;
/// The version of a scene where some node carries a stylized toon surface
/// (v21, ADR 0115: v19's layout with a [`TOON_BLOCK`] entry in the surfaces
/// section, PC and Web bakes only).
pub const TSCN_TOON_VERSION: u16 = 21;
/// The version of a scene where some node's material has maps (see
/// [`TSCN_VERSION`]).
pub const TSCN_SURFACE_VERSION: u16 = 23;
/// A surface set that a v23 reader would draw differently: a palette (issue
/// #367, ADR 0123), or a fourth slot, a projected one or a waterline (#188).
/// The layout is v23's.
pub const TSCN_PALETTE_VERSION: u16 = 24;
/// The version of a scene where some node has levels of `lod: Auto` (see
/// [`TSCN_VERSION`]).
pub const TSCN_LODS_VERSION: u16 = 27;
/// The version of a scene whose shadows ask for sun cascades (see
/// [`TSCN_VERSION`]).
pub const TSCN_CASCADES_VERSION: u16 = 28;
pub const TSCN_HEADER: usize = 12;
pub const TSCN_ENV_BYTES: usize = TSCN_ENV_V8_BYTES + TSCN_ENV_PHYSICS_BYTES;
/// The environment of a v11 blob: a v10 one and the props section's pointer.
pub const TSCN_ENV_V11_BYTES: usize = TSCN_ENV_BYTES + TSCN_ENV_PROPS_BYTES;
/// The props section's (offset, length) at the end of a v11 environment.
pub const TSCN_ENV_PROPS_BYTES: usize = 8;
/// The environment of a v12 blob: a v11 one and the surfaces section's pointer.
pub const TSCN_ENV_V12_BYTES: usize = TSCN_ENV_V11_BYTES + TSCN_ENV_SURFACES_BYTES;
/// The surfaces section's (offset, length) at the end of a v12 environment.
pub const TSCN_ENV_SURFACES_BYTES: usize = 8;
/// The environment of a v16 blob: a v12 one and the lights section's pointer.
pub const TSCN_ENV_V16_BYTES: usize = TSCN_ENV_V12_BYTES + TSCN_ENV_LIGHTS_BYTES;
/// The lights section's (offset, length) at the end of a v16 environment.
pub const TSCN_ENV_LIGHTS_BYTES: usize = 8;
/// The environment of a v19 blob: a v16 one and the pointers of the effects
/// section and the cameras section.
pub const TSCN_ENV_V19_BYTES: usize = TSCN_ENV_V16_BYTES + TSCN_ENV_TABLES_BYTES;
/// The version of a scene with a chunk directory (see [`TSCN_VERSION`]).
pub const TSCN_CHUNKS_VERSION: u16 = 22;
/// The version of a scene with painted masks, its `PNTM` chunk (issue #372).
pub const TSCN_PAINT_VERSION: u16 = 25;
/// The version of a scene with plants (see [`TSCN_VERSION`]).
pub const TSCN_FOLIAGE_VERSION: u16 = 26;
/// The chunk directory's (offset, length) in the environment (v22).
pub const TSCN_ENV_CHUNKS_BYTES: usize = 8;
/// The environment of a v22 blob: a v19 one and the chunk directory's pointer.
/// A v23 blob always has it, with no length when it has no chunk.
pub const TSCN_ENV_V22_BYTES: usize = TSCN_ENV_V19_BYTES + TSCN_ENV_CHUNKS_BYTES;
/// Bytes of one record of the chunk directory.
pub const TSCN_CHUNK_RECORD_BYTES: usize = 12;
/// The chunk of the doors (v22): per door `u16` node, `u8` portal, `u8`
/// preload in quarter metres, `u8` limit in tenths of a second, 3 zeros.
pub const TSCN_DOORS_TAG: [u8; 4] = *b"DOOR";
pub const TSCN_DOOR_BYTES: usize = 8;
/// The chunk of the cells' environments (v22): per cell that has one `u8`
/// cell, `u8` bit 0 it has fog, 2 zeros, `f32` ambient, its color, `f32` fog
/// near, `f32` fog far, the fog's color, `f32` exposure.
pub const TSCN_CELL_ENV_TAG: [u8; 4] = *b"CENV";
/// The chunk of the sun's cascades (v28, [`TSCN_CASCADES_VERSION`]).
pub const TSCN_CASCADES_TAG: [u8; 4] = *b"CASC";
pub const TSCN_CASCADES_BYTES: usize = 8;
pub const TSCN_CELL_ENV_BYTES: usize = 28;
/// The effects section's and the cameras section's (offset, length) at the end
/// of a v19 environment.
pub const TSCN_ENV_TABLES_BYTES: usize = 16;
/// The environment of a v23 blob: a v22 one and the pointer of the table of
/// surface sets.
pub const TSCN_ENV_V23_BYTES: usize = TSCN_ENV_V22_BYTES + TSCN_ENV_SETS_BYTES;
/// The table of surface sets' (offset, length) at the end of a v23
/// environment.
pub const TSCN_ENV_SETS_BYTES: usize = 8;
/// The version of a scene with a wind (issue #374).
pub const TSCN_WIND_VERSION: u16 = 29;
/// The wind's bytes: two `i16` of direction, then strength and gust.
pub const TSCN_ENV_WIND_BYTES: usize = 12;
/// A v29 environment: the last one before it, then the wind.
pub const TSCN_ENV_V29_BYTES: usize = TSCN_ENV_V23_BYTES + TSCN_ENV_WIND_BYTES;
/// Where the wind is in the environment.
pub const TSCN_ENV_WIND_AT: usize = TSCN_ENV_V29_BYTES - TSCN_ENV_WIND_BYTES;
/// The environment of a v8 blob (read by the migration in `parse`).
pub const TSCN_ENV_V8_BYTES: usize = 68 + TSCN_ENV_SHADOW_BYTES;
/// The physics section's (offset, length) at the end of the environment (v9+).
pub const TSCN_ENV_PHYSICS_BYTES: usize = 8;
/// The shadows block at the end of the environment (v5).
pub const TSCN_ENV_SHADOW_BYTES: usize = 16;
pub const TSCN_NODE_BYTES: usize = 16
    + 48
    + 4
    + 4
    + 4
    + 4
    + 4
    + 4
    + 12
    + 12
    + 4
    + 8
    + 12
    + 16
    + 8
    + TSCN_WATER_BYTES
    + TSCN_SHADOW_BYTES
    + TSCN_GLOW_BYTES
    + TSCN_PHYSICS_BYTES
    + TSCN_ACCESS_BYTES;
/// The water block at the end of a node (v4).
pub const TSCN_WATER_BYTES: usize = 28;
/// The shadow block near the end of a node (v5).
pub const TSCN_SHADOW_BYTES: usize = 28;
/// The glow block at the end of a node (v6).
pub const TSCN_GLOW_BYTES: usize = 16;
/// The physics block near the end of a node (v7).
pub const TSCN_PHYSICS_BYTES: usize = 24;
/// The accessibility block at the end of a node (v8).
pub const TSCN_ACCESS_BYTES: usize = NODE_ACCESS_BYTES;
/// Where a node's accessibility block starts.
const ACCESS_AT: usize = TSCN_NODE_BYTES - TSCN_ACCESS_BYTES;
/// Where a node's physics block starts.
const PHYSICS_AT: usize = ACCESS_AT - TSCN_PHYSICS_BYTES;
/// Where a node's glow block starts.
const GLOW_AT: usize = PHYSICS_AT - TSCN_GLOW_BYTES;
/// Where a node's shadow block starts.
const SHADOW_AT: usize = GLOW_AT - TSCN_SHADOW_BYTES;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SceneError {
    BadMagic,
    UnsupportedVersion(u16),
    Truncated,
    /// A string reference points outside the table or is not UTF-8.
    BadString,
    /// The physics section (v9, v10) is damaged.
    BadPhysics,
    /// The props section's pointer is outside the blob, or
    /// [`BakedScene::validate_props`] found it damaged.
    BadProps,
    /// The surfaces section's pointer (v12) is outside the blob, or
    /// [`BakedScene::validate_surfaces`] found it damaged.
    BadSurfaces,
    /// The lights section (v16): [`BakedScene::validate_lights`] found it
    /// damaged.
    BadLights,
    /// The effects section or the cameras section (v19):
    /// [`BakedScene::validate_tables`] found it damaged.
    BadTables,
    /// The table of surface sets (v23): [`BakedScene::validate_surface_sets`]
    /// found it damaged, or a node names a set it does not have.
    BadSurfaceSets,
    /// The chunk directory (v22), or a chunk it names, leaves the blob.
    BadChunks,
}

/// A parsed baked scene, borrowing a `'static` blob (`Platform::blob`).
#[derive(Clone, Copy, Debug)]
pub struct BakedScene {
    bytes: &'static [u8],
    node_count: usize,
    strings: usize,
    /// Environment bytes (v8's are 8 fewer).
    env: usize,
}

#[inline]
fn rd_u32(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

#[inline]
fn rd_f32(d: &[u8], at: usize) -> f32 {
    f32::from_bits(rd_u32(d, at))
}

#[inline]
fn rd_vec3(d: &[u8], at: usize) -> Vec3 {
    Vec3::new(rd_f32(d, at), rd_f32(d, at + 4), rd_f32(d, at + 8))
}

#[inline]
fn rd_rgba(d: &[u8], at: usize) -> Color {
    Color::rgba(d[at], d[at + 1], d[at + 2], d[at + 3])
}

/// Node record `at`'s collider (shared by [`BakedScene::node`] and
/// [`TscnView`]).
fn node_collider(d: &[u8], at: usize) -> Option<Collider> {
    let b = at + 64;
    let flags = rd_u32(d, b);
    let (x, y, z) = (rd_f32(d, b + 24), rd_f32(d, b + 28), rd_f32(d, b + 32));
    let shape = match (flags >> 12) & 7 {
        1 => Shape::Box {
            half: Vec3::new(x, y, z),
        },
        2 => Shape::Sphere { radius: x },
        3 => Shape::Capsule {
            radius: x,
            height: y,
        },
        4 => Shape::Ramp {
            half: Vec3::new(x, y, z),
            dir: crate::physics::RampDir::from_code(d[at + PHYSICS_AT + 3]),
        },
        5 => Shape::Mesh {
            mesh: rd_u32(d, at + PHYSICS_AT + 4),
            half: Vec3::new(x, y, z),
        },
        _ => return None,
    };
    let ph = at + PHYSICS_AT;
    Some(Collider {
        shape,
        offset: rd_vec3(d, b + 36),
        trigger: flags & (1 << 15) != 0,
        layer: u16::from_le_bytes([d[ph], d[ph + 1]]),
        one_way: d[ph + 2] != 0,
    })
}

fn node_matrix(d: &[u8], at: usize) -> Mat34 {
    let mut matrix = Mat34::IDENTITY;
    for (r, row) in matrix.m.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            *cell = rd_f32(d, at + 16 + (r * 4 + c) * 4);
        }
    }
    matrix
}

/// Header, environment size and where the data table starts.
fn tscn_layout(bytes: &[u8]) -> Result<(usize, usize, usize), SceneError> {
    if bytes.len() < TSCN_HEADER + TSCN_ENV_V8_BYTES {
        return Err(SceneError::Truncated);
    }
    if &bytes[0..4] != TSCN_MAGIC {
        return Err(SceneError::BadMagic);
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    // The migration (ADR 0005 §3): a v9 blob is a v10 one without turned
    // boxes (its section's reserved field is 0), a v8 blob is a v9 one
    // without the physics section's pointer, a v10 one is a v11 without
    // the props section's, a v11 one is a v12 without the surfaces
    // section's, and a v12 one is a v13, a v14 or a v15 whose materials are
    // the defaults, a v15 one is a v16 without the lights section's, and a
    // v16 one is a v17 with a block of props per node, and a v17 one a v18
    // with the first nine types, and a v18 one a v19 without the effects
    // section's pointer and the cameras section's, and a v21 one a v23
    // without the scene directory's pointer and the surface sets'.
    let env = match version {
        // (v26 to v28 have the environment of the version before them: when
        // one of v24 or v25 adds bytes to it, they have them too, at length 0.
        // v24 adds to the sets; v25 and v28 add a chunk, so all have v23's.)
        TSCN_SURFACE_VERSION
        | TSCN_PALETTE_VERSION
        | TSCN_PAINT_VERSION
        | TSCN_FOLIAGE_VERSION
        | TSCN_LODS_VERSION
        | TSCN_CASCADES_VERSION => TSCN_ENV_V23_BYTES,
        TSCN_WIND_VERSION => TSCN_ENV_V29_BYTES,
        TSCN_CHUNKS_VERSION => TSCN_ENV_V22_BYTES,
        TSCN_TABLES_VERSION..=TSCN_TOON_VERSION => TSCN_ENV_V19_BYTES,
        TSCN_LIGHTS_VERSION..=TSCN_TYPES_VERSION => TSCN_ENV_V16_BYTES,
        TSCN_SURFACES_VERSION..=TSCN_LIQUID_VERSION => TSCN_ENV_V12_BYTES,
        TSCN_PROPS_VERSION => TSCN_ENV_V11_BYTES,
        TSCN_VERSION | TSCN_BASE_VERSION => TSCN_ENV_BYTES,
        8 => TSCN_ENV_V8_BYTES,
        _ => return Err(SceneError::UnsupportedVersion(version)),
    };
    let node_count = rd_u32(bytes, 8) as usize;
    let strings = node_count
        .checked_mul(TSCN_NODE_BYTES)
        .and_then(|n| n.checked_add(TSCN_HEADER + env))
        .ok_or(SceneError::Truncated)?;
    if bytes.len() < strings {
        return Err(SceneError::Truncated);
    }
    Ok((env, node_count, strings))
}

/// The records of the chunk directory of a blob laid out as `tscn_layout`
/// says (v22), checked: every chunk lies in the blob, tags ascending. Empty
/// without one.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn tscn_directory(bytes: &[u8], env: usize, strings: usize) -> Result<&[u8], SceneError> {
    if env < TSCN_ENV_V22_BYTES {
        return Ok(&[]);
    }
    let e = TSCN_HEADER + TSCN_ENV_V19_BYTES;
    let (off, len) = (rd_u32(bytes, e) as usize, rd_u32(bytes, e + 4) as usize);
    if len == 0 {
        return Ok(&[]);
    }
    let directory = strings
        .checked_add(off)
        .and_then(|start| bytes.get(start..start.checked_add(len)?))
        .ok_or(SceneError::BadChunks)?;
    if len < 4 {
        return Err(SceneError::BadChunks);
    }
    let records = &directory[4..];
    let whole = (rd_u32(directory, 0) as usize).checked_mul(TSCN_CHUNK_RECORD_BYTES);
    if whole != Some(records.len()) {
        return Err(SceneError::BadChunks);
    }
    let mut last = None;
    for r in records.as_chunks::<TSCN_CHUNK_RECORD_BYTES>().0 {
        let tag = u32::from_be_bytes([r[0], r[1], r[2], r[3]]);
        if last.is_some_and(|l| l >= tag) || chunk_bytes(bytes, strings, r).is_none() {
            return Err(SceneError::BadChunks);
        }
        last = Some(tag);
    }
    Ok(records)
}

/// The bytes a directory record names.
fn chunk_bytes<'a>(bytes: &'a [u8], strings: usize, record: &[u8]) -> Option<&'a [u8]> {
    let start = strings.checked_add(rd_u32(record, 4) as usize)?;
    bytes.get(start..start.checked_add(rd_u32(record, 8) as usize)?)
}

fn tscn_chunk(bytes: &[u8], env: usize, strings: usize, tag: [u8; 4]) -> Option<&[u8]> {
    tscn_directory(bytes, env, strings)
        .ok()?
        .as_chunks::<TSCN_CHUNK_RECORD_BYTES>()
        .0
        .iter()
        .find(|r| r[..4] == tag)
        .and_then(|r| chunk_bytes(bytes, strings, r))
}

/// The physics section of a blob laid out as `tscn_layout` says.
fn tscn_physics(
    bytes: &[u8],
    env: usize,
    strings: usize,
) -> Result<Option<crate::physics::BakedPhysics<'_>>, SceneError> {
    if env < TSCN_ENV_BYTES {
        return Ok(None);
    }
    let e = TSCN_HEADER + TSCN_ENV_V8_BYTES;
    let (off, len) = (rd_u32(bytes, e) as usize, rd_u32(bytes, e + 4) as usize);
    if len == 0 {
        return Ok(None);
    }
    let start = strings.checked_add(off).ok_or(SceneError::BadPhysics)?;
    let end = start.checked_add(len).ok_or(SceneError::BadPhysics)?;
    let data = bytes.get(start..end).ok_or(SceneError::BadPhysics)?;
    crate::physics::BakedPhysics::parse(data)
        .map(Some)
        .map_err(|_| SceneError::BadPhysics)
}

/// The props section's bytes of a blob laid out as `tscn_layout` says (v11):
/// the pointer must name bytes inside the data table. `parse` does not look
/// at it (nor at the section): a damaged pointer or section answers an empty
/// reader, and [`BakedScene::validate_props`] says what is wrong. Not
/// checking here keeps all of it out of every console ROM that parses a
/// scene and never reads props.
fn tscn_props(bytes: &[u8], env: usize, strings: usize) -> Result<Option<&[u8]>, SceneError> {
    if env < TSCN_ENV_V11_BYTES {
        return Ok(None);
    }
    let e = TSCN_HEADER + TSCN_ENV_BYTES;
    let (off, len) = (rd_u32(bytes, e) as usize, rd_u32(bytes, e + 4) as usize);
    if len == 0 {
        return Ok(None);
    }
    let start = strings.checked_add(off).ok_or(SceneError::BadProps)?;
    let end = start.checked_add(len).ok_or(SceneError::BadProps)?;
    bytes.get(start..end).map(Some).ok_or(SceneError::BadProps)
}

/// The section of a blob as a reader for its `node_count` nodes (an entity
/// reference past them reads as unset).
fn tscn_props_section(
    bytes: &[u8],
    env: usize,
    strings: usize,
    node_count: usize,
) -> crate::props::PropsSection<'_> {
    let data = tscn_props(bytes, env, strings)
        .ok()
        .flatten()
        .unwrap_or(&[]);
    crate::props::PropsSection::new(data).for_nodes(node_count)
}

/// [`crate::props::PropsSection::parse_for`] over a blob's section: every
/// count, offset, text and node index it holds. Not run by `parse`.
fn tscn_validate_props(
    bytes: &[u8],
    env: usize,
    strings: usize,
    node_count: usize,
) -> Result<(), SceneError> {
    match tscn_props(bytes, env, strings)? {
        Some(data) => crate::props::PropsSection::parse_for(data, node_count)
            .map(|_| ())
            .map_err(|_| SceneError::BadProps),
        None => Ok(()),
    }
}

/// The surfaces section's bytes of a blob laid out as `tscn_layout` says
/// (v12): like [`tscn_props`], the pointer must name bytes inside the data
/// table and `parse` does not look further.
fn tscn_surfaces(bytes: &[u8], env: usize, strings: usize) -> Result<Option<&[u8]>, SceneError> {
    if env < TSCN_ENV_V12_BYTES {
        return Ok(None);
    }
    let e = TSCN_HEADER + TSCN_ENV_V11_BYTES;
    let (off, len) = (rd_u32(bytes, e) as usize, rd_u32(bytes, e + 4) as usize);
    if len == 0 {
        return Ok(None);
    }
    let start = strings.checked_add(off).ok_or(SceneError::BadSurfaces)?;
    let end = start.checked_add(len).ok_or(SceneError::BadSurfaces)?;
    bytes
        .get(start..end)
        .map(Some)
        .ok_or(SceneError::BadSurfaces)
}

/// Node `node`'s surface block in a surfaces section (`None`: it has none,
/// or the section is damaged).
fn section_surfaces(data: &[u8], node: usize) -> Option<&[u8; NODE_SURFACES_BYTES]> {
    let count = u32::from_le_bytes(data.get(0..4)?.try_into().ok()?) as usize;
    let table = data.get(4..count.checked_mul(4)?.checked_add(4)?)?;
    // Ascending node indices: a binary search.
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let at = rd_u32(table, mid * 4) as usize;
        match at.cmp(&node) {
            core::cmp::Ordering::Less => lo = mid + 1,
            core::cmp::Ordering::Greater => hi = mid,
            core::cmp::Ordering::Equal => {
                let start = 4 + count * 4 + mid * NODE_SURFACES_BYTES;
                return data
                    .get(start..start + NODE_SURFACES_BYTES)?
                    .try_into()
                    .ok();
            }
        }
    }
    None
}

/// Every count, node index and surface of a surfaces section
/// ([`BakedScene::validate_surfaces`]).
fn parse_surfaces(data: &[u8], node_count: usize) -> Result<(), SceneError> {
    let bad = SceneError::BadSurfaces;
    let count = u32::from_le_bytes(data.get(0..4).ok_or(bad)?.try_into().map_err(|_| bad)?);
    let count = count as usize;
    let want = count
        .checked_mul(4 + NODE_SURFACES_BYTES)
        .and_then(|n| n.checked_add(4))
        .ok_or(bad)?;
    if data.len() != want {
        return Err(bad);
    }
    let mut last = None;
    for k in 0..count {
        let node = rd_u32(data, 4 + k * 4) as usize;
        if node >= node_count || last.is_some_and(|l| l >= node) {
            return Err(bad);
        }
        last = Some(node);
        let block = &data[4 + count * 4 + k * NODE_SURFACES_BYTES..][..NODE_SURFACES_BYTES];
        match block[0] {
            CUTOFF_BLOCK => {
                if block[2..].iter().any(|&b| b != 0) {
                    return Err(bad);
                }
            }
            LIQUID_BLOCK => {}
            MAPS_BLOCK => {
                let cut = block[1] > 1 || (block[1] == 0 && block[2] != 0);
                let more = block[3] != 0 || block[8..].iter().any(|&b| b != 0);
                if cut || more || block[4..8] == [0; 4] {
                    return Err(bad);
                }
            }
            TOON_BLOCK => {
                let cut = &block[1 + crate::toon::TOON_BYTES..];
                if cut[0] > 1 || (cut[0] == 0 && cut[1] != 0) || cut[2..].iter().any(|&b| b != 0) {
                    return Err(bad);
                }
            }
            _ => {
                if block_len(block.try_into().map_err(|_| bad)?).is_none()
                    || block[1] > 1
                    || (block[1] == 0 && block[2] != 0)
                    || block[3] != 0
                {
                    return Err(bad);
                }
            }
        }
    }
    Ok(())
}

fn tscn_validate_surfaces(
    bytes: &[u8],
    env: usize,
    strings: usize,
    node_count: usize,
) -> Result<(), SceneError> {
    match tscn_surfaces(bytes, env, strings)? {
        Some(data) => parse_surfaces(data, node_count),
        None => Ok(()),
    }
}

/// The lights section's bytes of a blob laid out as `tscn_layout` says (v16):
/// empty without one or when its pointer leaves the data table.
fn tscn_lights(bytes: &[u8], env: usize, strings: usize) -> &[u8] {
    if env < TSCN_ENV_V16_BYTES {
        return &[];
    }
    let e = TSCN_HEADER + TSCN_ENV_V12_BYTES;
    let (off, len) = (rd_u32(bytes, e) as usize, rd_u32(bytes, e + 4) as usize);
    strings
        .checked_add(off)
        .and_then(|start| bytes.get(start..start.checked_add(len)?))
        .unwrap_or(&[])
}

/// The bytes of the effects section (`which` 0) or of the cameras section (1)
/// of a blob laid out as `tscn_layout` says (v19): empty without one or when
/// its pointer leaves the data table.
fn tscn_table(bytes: &[u8], env: usize, strings: usize, which: usize) -> &[u8] {
    if env < TSCN_ENV_V19_BYTES {
        return &[];
    }
    let e = TSCN_HEADER + TSCN_ENV_V16_BYTES + which * 8;
    let (off, len) = (rd_u32(bytes, e) as usize, rd_u32(bytes, e + 4) as usize);
    strings
        .checked_add(off)
        .and_then(|start| bytes.get(start..start.checked_add(len)?))
        .unwrap_or(&[])
}

/// The table of surface sets of a blob laid out as `tscn_layout` says (v23):
/// its count, then its bytes. Empty without one or when its pointer leaves the
/// data table.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn tscn_sets(bytes: &[u8], env: usize, strings: usize) -> &[u8] {
    if env < TSCN_ENV_V23_BYTES {
        return &[];
    }
    let e = TSCN_HEADER + TSCN_ENV_V22_BYTES;
    let (off, len) = (rd_u32(bytes, e) as usize, rd_u32(bytes, e + 4) as usize);
    strings
        .checked_add(off)
        .and_then(|start| bytes.get(start..start.checked_add(len)?))
        .unwrap_or(&[])
}

/// The sets of a table's bytes: as many as it says and holds.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn sets_of(data: &[u8]) -> crate::SurfaceSets<'_> {
    let Some((count, sets)) = data.split_first_chunk() else {
        return crate::SurfaceSets::NONE;
    };
    let len = (u32::from_le_bytes(*count) as usize)
        .saturating_mul(crate::surface_set::SURFACE_SET_BYTES)
        .min(sets.len());
    crate::SurfaceSets::new(&sets[..len])
}

/// The table is whole, and every surface record that names a set names one of
/// it ([`BakedScene::validate_surface_sets`]).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn tscn_validate_sets(
    bytes: &[u8],
    env: usize,
    strings: usize,
    node_count: usize,
) -> Result<(), SceneError> {
    let data = tscn_sets(bytes, env, strings);
    let count = match data.split_first_chunk() {
        Some((n, _)) => u32::from_le_bytes(*n) as usize,
        None => 0,
    };
    let said = match env >= TSCN_ENV_V23_BYTES {
        true => rd_u32(bytes, TSCN_HEADER + TSCN_ENV_V22_BYTES + 4) as usize,
        false => 0,
    };
    let want = count
        .checked_mul(crate::surface_set::SURFACE_SET_BYTES)
        .and_then(|n| n.checked_add(4));
    let whole = data.len() == said && (said == 0 || want == Some(said));
    let blocks = tscn_surfaces(bytes, env, strings)?.unwrap_or(&[]);
    let named = |node: usize| {
        let Some(block) = section_surfaces(blocks, node) else {
            return true;
        };
        if block[0] == MAPS_BLOCK {
            return rd_u32(block, 4) as usize <= count;
        }
        if block_len(block).is_none() {
            return true;
        }
        let s = SubmeshSurfaces::decode(block);
        (0..s.len).all(|i| (s.sets[i] as usize) <= count)
            && (0..s.len).all(|i| {
                let at = 4 + i * SURFACE_RECORD_BYTES;
                block[at + 2] & RECORD_SET == 0 || rd_u32(block, at + 16) == s.sets[i] as u32
            })
    };
    match whole && (0..node_count).all(named) {
        true => Ok(()),
        false => Err(SceneError::BadSurfaceSets),
    }
}

fn tscn_validate_tables(
    bytes: &[u8],
    env: usize,
    strings: usize,
    node_count: usize,
) -> Result<(), SceneError> {
    if env < TSCN_ENV_V19_BYTES {
        return Ok(());
    }
    let section = |which: usize| {
        let data = tscn_table(bytes, env, strings, which);
        let len = rd_u32(bytes, TSCN_HEADER + TSCN_ENV_V16_BYTES + which * 8 + 4);
        // (A pointer that leaves the blob reads as no section: not whole.)
        (data.len() == len as usize).then_some(data)
    };
    use crate::scene_table::{SceneCamera, SceneEffect, section_is_whole};
    let effects = section(0).is_some_and(|d| section_is_whole::<SceneEffect>(d, node_count));
    let cameras = section(1).is_some_and(|d| section_is_whole::<SceneCamera>(d, node_count));
    if effects && cameras {
        Ok(())
    } else {
        Err(SceneError::BadTables)
    }
}

fn tscn_validate_lights(
    bytes: &[u8],
    env: usize,
    strings: usize,
    node_count: usize,
) -> Result<(), SceneError> {
    if env < TSCN_ENV_V16_BYTES {
        return Ok(());
    }
    let word_of = |i: usize| node_light(bytes, TSCN_HEADER + env + i * TSCN_NODE_BYTES);
    // (From v17 on the pointer is there without a light too, with no length:
    // no section, and no node may name a light.)
    let whole = if rd_u32(bytes, TSCN_HEADER + TSCN_ENV_V12_BYTES + 4) == 0 {
        (0..node_count).all(|i| word_of(i) == 0)
    } else {
        let data = tscn_lights(bytes, env, strings);
        crate::scene_light::section_is_whole(data, node_count, word_of)
    };
    if whole {
        Ok(())
    } else {
        Err(SceneError::BadLights)
    }
}

/// A TSCN blob's physics without a [`BakedScene`] (which needs `'static`
/// bytes): what a scene streamed in its own asset group
/// (`Platform::group_blob`, borrowed until the group unloads) loads its
/// collision from. The baked section, or the nodes' colliders.
#[derive(Clone, Copy, Debug)]
pub struct TscnView<'a> {
    bytes: &'a [u8],
    env: usize,
    node_count: usize,
    strings: usize,
}

impl<'a> TscnView<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, SceneError> {
        let (env, node_count, strings) = tscn_layout(bytes)?;
        tscn_physics(bytes, env, strings)?;
        tscn_directory(bytes, env, strings)?;
        Ok(TscnView {
            bytes,
            env,
            node_count,
            strings,
        })
    }

    pub fn node_count(&self) -> usize {
        self.node_count
    }

    /// The chunk `tag` of a v22 blob ([`BakedScene::chunk`]).
    pub fn chunk(&self, tag: [u8; 4]) -> Option<&'a [u8]> {
        tscn_chunk(self.bytes, self.env, self.strings, tag)
    }

    /// The baked physics section (v9, v10), if any.
    pub fn physics(&self) -> Option<crate::physics::BakedPhysics<'a>> {
        tscn_physics(self.bytes, self.env, self.strings)
            .ok()
            .flatten()
    }

    /// The props section (v11), if any: the typed game data of the nodes
    /// (read with bounds checks; [`validate_props`](Self::validate_props)).
    pub fn props_section(&self) -> crate::props::PropsSection<'a> {
        tscn_props_section(self.bytes, self.env, self.strings, self.node_count)
    }

    /// Node `i`'s props (its first block), `None` when it has none.
    pub fn props(&self, i: usize) -> Option<crate::props::Props<'a>> {
        self.props_section().props(i)
    }

    /// Every block of props of node `i`, in the order of the file
    /// ([`crate::props::PropsSection::blocks`]).
    pub fn blocks(&self, i: usize) -> impl Iterator<Item = crate::props::Props<'a>> + use<'a> {
        self.props_section().blocks(i)
    }

    /// Node `i`'s `nth` block (from 0) of `kind`.
    pub fn block(&self, i: usize, kind: &str, nth: usize) -> Option<crate::props::Props<'a>> {
        self.props_section().block(i, kind, nth)
    }

    /// [`BakedScene::validate_props`].
    pub fn validate_props(&self) -> Result<(), SceneError> {
        tscn_validate_props(self.bytes, self.env, self.strings, self.node_count)
    }

    /// [`BakedScene::validate_surfaces`].
    pub fn validate_surfaces(&self) -> Result<(), SceneError> {
        tscn_validate_surfaces(self.bytes, self.env, self.strings, self.node_count)
    }

    /// [`BakedScene::surface_sets`].
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn surface_sets(&self) -> crate::SurfaceSets<'a> {
        sets_of(tscn_sets(self.bytes, self.env, self.strings))
    }

    /// [`BakedScene::validate_surface_sets`].
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn validate_surface_sets(&self) -> Result<(), SceneError> {
        tscn_validate_sets(self.bytes, self.env, self.strings, self.node_count)
    }

    /// [`BakedScene::validate_lights`].
    pub fn validate_lights(&self) -> Result<(), SceneError> {
        tscn_validate_lights(self.bytes, self.env, self.strings, self.node_count)
    }

    /// [`BakedScene::validate_tables`].
    pub fn validate_tables(&self) -> Result<(), SceneError> {
        tscn_validate_tables(self.bytes, self.env, self.strings, self.node_count)
    }

    /// Node `i`'s collider: (cell, collider, world matrix), `None` without
    /// one ([`crate::physics::gather_nodes`]'s input).
    pub fn collider(&self, i: usize) -> Option<(u8, Collider, Mat34)> {
        if i >= self.node_count {
            return None;
        }
        let at = TSCN_HEADER + self.env + i * TSCN_NODE_BYTES;
        let cell = self.bytes[at + 64 + 72];
        node_collider(self.bytes, at).map(|c| (cell, c, node_matrix(self.bytes, at)))
    }
}

impl BakedScene {
    pub fn parse(bytes: &'static [u8]) -> Result<Self, SceneError> {
        let (env, node_count, strings) = tscn_layout(bytes)?;
        let scene = BakedScene {
            bytes,
            node_count,
            strings,
            env,
        };
        tscn_physics(bytes, env, strings)?;
        tscn_directory(bytes, env, strings)?;
        for i in 0..node_count {
            let at = scene.node_at(i);
            for field in [at, at + 8] {
                scene.string(rd_u32(bytes, field), rd_u32(bytes, field + 4))?;
            }
            let lod = at + 64 + 52;
            scene.data(
                rd_u32(bytes, lod),
                rd_u32(bytes, lod + 4).saturating_mul(LOD_RECORD_BYTES as u32),
            )?;
        }
        Ok(scene)
    }

    pub fn node_count(&self) -> usize {
        self.node_count
    }

    fn node_at(&self, i: usize) -> usize {
        TSCN_HEADER + self.env + i * TSCN_NODE_BYTES
    }

    /// The same blob as a [`TscnView`] (its physics, without strings).
    pub fn view(&self) -> TscnView<'static> {
        TscnView {
            bytes: self.bytes,
            env: self.env,
            node_count: self.node_count,
            strings: self.strings,
        }
    }

    /// The doors of the scene (v22), in portal order. A record cut short is
    /// left out ([`validate_vis`](Self::validate_vis)).
    pub fn doors(&self) -> impl Iterator<Item = DoorDef> + use<> {
        let data = self.chunk(TSCN_DOORS_TAG).unwrap_or(&[]);
        let records = data.as_chunks::<TSCN_DOOR_BYTES>().0;
        records.iter().map(|r| DoorDef {
            item: u16::from_le_bytes([r[0], r[1]]) as u32,
            portal: r[2],
            preload: r[3] as f32 * 0.25,
            limit: r[4] as f32 * 0.1,
        })
    }

    /// What `cell` changes of the environment (v22).
    pub fn cell_env(&self, cell: u8) -> Option<CellEnv> {
        let data = self.chunk(TSCN_CELL_ENV_TAG)?;
        let records = data.as_chunks::<TSCN_CELL_ENV_BYTES>().0;
        let r = records.iter().find(|r| r[0] == cell)?;
        Some(CellEnv {
            ambient: rd_f32(r, 4),
            ambient_color: rd_rgba(r, 8),
            fog: if r[1] & 1 != 0 {
                Fog {
                    near: rd_f32(r, 12),
                    far: rd_f32(r, 16),
                    color: rd_rgba(r, 20),
                }
            } else {
                Fog::NONE
            },
            exposure: rd_f32(r, 24),
        })
    }

    /// The chunks of the doors and of the cells' environments are whole.
    pub fn validate_vis(&self) -> Result<(), SceneError> {
        for (tag, bytes) in [
            (TSCN_DOORS_TAG, TSCN_DOOR_BYTES),
            (TSCN_CELL_ENV_TAG, TSCN_CELL_ENV_BYTES),
        ] {
            if self.chunk(tag).is_some_and(|d| d.len() % bytes != 0) {
                return Err(SceneError::BadChunks);
            }
        }
        Ok(())
    }

    /// The chunk `tag` of a v22 blob, `None` without it. What is in it is
    /// not checked: each kind of chunk has its own reader.
    pub fn chunk(&self, tag: [u8; 4]) -> Option<&'static [u8]> {
        tscn_chunk(self.bytes, self.env, self.strings, tag)
    }

    /// The painted nodes (`PNTM`, v25, issue #372): (node, mask blob)
    /// records for [`NodeOpts::masks`]; empty without one.
    pub fn masks(&self) -> &'static [[u8; 8]] {
        self.chunk(*b"PNTM").map_or(&[], |c| c.as_chunks().0)
    }

    /// The blob's format version (8 to 29: the writer picks the lowest that
    /// holds the scene, see [`TSCN_VERSION`]).
    pub fn version(&self) -> u16 {
        u16::from_le_bytes([self.bytes[4], self.bytes[5]])
    }

    /// The baked physics section (issue #115): every cell's solids,
    /// triggers, mesh colliders and grid. `None` for a v8 blob or a scene
    /// without colliders: gather them with
    /// [`physics::gather_nodes`](crate::physics::gather_nodes) and grid them
    /// with [`physics::build_parts`](crate::physics::build_parts) instead.
    pub fn physics(&self) -> Option<crate::physics::BakedPhysics<'static>> {
        tscn_physics(self.bytes, self.env, self.strings)
            .ok()
            .flatten()
    }

    /// The props section (v11, issue #174, ADR 0053): the typed game data
    /// of the nodes that have any. Empty for a scene without props (a v9 or
    /// v8 blob, or a v11 one that wrote none). [`parse`](Self::parse) does not
    /// look at it; a pointer outside the blob gives an empty reader, every
    /// read checks its bounds (a damaged section answers `None`, an entity
    /// reference past the scene's nodes reads as unset), and
    /// [`validate_props`](Self::validate_props) says whether the section is
    /// sound.
    pub fn props_section(&self) -> crate::props::PropsSection<'static> {
        tscn_props_section(self.bytes, self.env, self.strings, self.node_count)
    }

    /// Whether the props section is whole: every count, offset, text and
    /// node index it holds is valid ([`crate::props::PropsSection::parse_for`]).
    /// `parse` does not run it, so a console that never calls this links none
    /// of the validator; tools, the PC host and the fuzz target do.
    pub fn validate_props(&self) -> Result<(), SceneError> {
        tscn_validate_props(self.bytes, self.env, self.strings, self.node_count)
    }

    /// Node `i`'s props (`get_f32("speed")`, `get_ref("target")`, ...), by
    /// the index `node(i)` and the exported `NODES` share. `None` when the
    /// node has none. No allocation: a reader over the blob.
    pub fn props(&self, i: usize) -> Option<crate::props::Props<'static>> {
        self.props_section().props(i)
    }

    /// Every block of props of node `i`, in the order of the file
    /// ([`crate::props::PropsSection::blocks`]).
    pub fn blocks(&self, i: usize) -> impl Iterator<Item = crate::props::Props<'static>> + use<> {
        self.props_section().blocks(i)
    }

    /// Node `i`'s `nth` block (from 0) of `kind`.
    pub fn block(&self, i: usize, kind: &str, nth: usize) -> Option<crate::props::Props<'static>> {
        self.props_section().block(i, kind, nth)
    }

    /// Whether the surfaces section (v12) is whole: every count, node index
    /// and surface it holds is valid. `parse` does not run it, so a console
    /// that never calls this links none of the validator; tools, the PC host
    /// and the fuzz target do.
    pub fn validate_surfaces(&self) -> Result<(), SceneError> {
        tscn_validate_surfaces(self.bytes, self.env, self.strings, self.node_count)
    }

    /// The surfaces with maps its nodes' materials are (v23, issue #365, ADR
    /// 0121): what [`draw_nodes_surfaced`] takes, and
    /// [`SceneNode::surface`]. None when the table is damaged, and on the
    /// consoles, whose scenes hold none.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn surface_sets(&self) -> crate::SurfaceSets<'static> {
        let bytes: &'static [u8] = self.bytes;
        sets_of(tscn_sets(bytes, self.env, self.strings))
    }

    /// Whether the table of surface sets (v23) is whole and every node names
    /// one of it. `parse` does not run it.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn validate_surface_sets(&self) -> Result<(), SceneError> {
        tscn_validate_sets(self.bytes, self.env, self.strings, self.node_count)
    }

    /// Draw its nodes as `view` sees them, each in the whole of its material:
    /// [`draw_nodes_surfaced`] with the scene's own table. What a game that
    /// draws a baked scene as it is calls.
    pub fn draw(&self, renderer: &mut dyn Renderer, view: &NodeView) {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        let sets = self.surface_sets();
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        let sets = crate::SurfaceSets::NONE;
        for node in self.nodes() {
            draw_nodes_surfaced(renderer, core::slice::from_ref(&node), view, sets);
        }
    }

    /// The lights the scene's nodes carry (v16, issue #176, ADR 0088): what
    /// [`SceneNode::light`] counts into, and a
    /// [`LightPicker`](crate::LightPicker) chooses from. None when the
    /// section is damaged.
    pub fn lights(&self) -> crate::SceneLights {
        let bytes: &'static [u8] = self.bytes;
        let data = tscn_lights(bytes, self.env, self.strings);
        crate::SceneLights::Packed(crate::scene_light::section_records(data))
    }

    /// Whether the lights section (v16) is whole: its count, one light per
    /// node in order and the node naming it, every number finite and in its
    /// range (no negative radius, no spot whose inner cone passes its outer
    /// one). A blob without the section is whole when no node names a light.
    /// `parse` does not run it.
    pub fn validate_lights(&self) -> Result<(), SceneError> {
        tscn_validate_lights(self.bytes, self.env, self.strings, self.node_count)
    }

    /// The particle effects the scene's nodes carry (v19, issue #339, ADR
    /// 0107). None when the section is damaged.
    pub fn effects(&self) -> crate::SceneEffects {
        let bytes: &'static [u8] = self.bytes;
        crate::scene_table::section_records(tscn_table(bytes, self.env, self.strings, 0))
    }

    /// The cameras the scene's nodes carry (v19, issue #339, ADR 0107), beside
    /// the environment's. None when the section is damaged.
    pub fn cameras(&self) -> crate::SceneCameras {
        let bytes: &'static [u8] = self.bytes;
        crate::scene_table::section_records(tscn_table(bytes, self.env, self.strings, 1))
    }

    /// Whether the effects section and the cameras section (v19) are whole:
    /// their counts, one record per node in order, numbers a bake writes.
    /// `parse` does not run it.
    pub fn validate_tables(&self) -> Result<(), SceneError> {
        tscn_validate_tables(self.bytes, self.env, self.strings, self.node_count)
    }

    /// Raw bytes `offset..offset+len` of the data table.
    fn data(&self, offset: u32, len: u32) -> Result<&'static [u8], SceneError> {
        let start = self
            .strings
            .checked_add(offset as usize)
            .ok_or(SceneError::BadString)?;
        let end = start
            .checked_add(len as usize)
            .ok_or(SceneError::BadString)?;
        let bytes: &'static [u8] = self.bytes;
        bytes.get(start..end).ok_or(SceneError::BadString)
    }

    fn string(&self, offset: u32, len: u32) -> Result<&'static str, SceneError> {
        core::str::from_utf8(self.data(offset, len)?).map_err(|_| SceneError::BadString)
    }

    pub fn clear(&self) -> Color {
        let e = TSCN_HEADER;
        Color::rgb(self.bytes[e], self.bytes[e + 1], self.bytes[e + 2])
    }

    pub fn camera(&self) -> Camera3 {
        let e = TSCN_HEADER + 4;
        Camera3 {
            eye: rd_vec3(self.bytes, e),
            target: rd_vec3(self.bytes, e + 12),
            fov_y: rd_f32(self.bytes, e + 24),
            ..Camera3::DEFAULT
        }
    }

    pub fn light(&self) -> Light {
        let e = TSCN_HEADER + 32;
        Light {
            dir: rd_vec3(self.bytes, e),
            ambient: rd_f32(self.bytes, e + 12),
            color: rd_rgba(self.bytes, e + 16),
            ambient_color: rd_rgba(self.bytes, e + 20),
            fog: Fog {
                color: rd_rgba(self.bytes, e + 24),
                near: rd_f32(self.bytes, e + 28),
                far: rd_f32(self.bytes, e + 32),
            },
            // Not in TSCN: a baked scene's light has one ambient color and
            // no rim (ADR 0043 §3).
            ..Light::DEFAULT
        }
    }

    /// The scene's shadows (`None`: off), for `Renderer::set_shadows`.
    pub fn shadows(&self) -> Option<ShadowSettings> {
        let e = TSCN_HEADER + 68;
        let d = self.bytes;
        if d[e] == 0 {
            return None;
        }
        #[cfg_attr(any(target_os = "none", target_os = "horizon"), allow(unused_mut))]
        let mut s = ShadowSettings {
            tier_max: match d[e + 1] {
                0 => ShadowTier::None,
                1 => ShadowTier::Blob,
                2 => ShadowTier::Planar,
                _ => ShadowTier::Map,
            },
            map_size: u16::from_le_bytes([d[e + 2], d[e + 3]]),
            distance: rd_f32(d, e + 4),
            softness: d[e + 8],
            color: rd_rgba(d, e + 12),
            // TSCN v5 predates contact hardening (#86): a baked scene
            // gets ADR 0025's look; a game sets them over it.
            ..ShadowSettings::DEFAULT
        };
        // The sun's cascades (v28): the consoles draw no shadow map.
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if let Some(c) = self
            .chunk(TSCN_CASCADES_TAG)
            .and_then(|c| c.first_chunk::<TSCN_CASCADES_BYTES>())
        {
            s.cascades = c[0];
            let split = f32::from_le_bytes([c[4], c[5], c[6], c[7]]);
            if split.is_finite() {
                s.cascade_split = split.clamp(0.0, 1.0);
            }
        }
        Some(s.clamped())
    }

    /// The scene's wind (v29, issue #374), for `Renderer::set_wind`; `None`
    /// without one.
    pub fn wind(&self) -> Option<crate::wind::Wind> {
        if self.env < TSCN_ENV_V29_BYTES {
            return None;
        }
        let at = TSCN_HEADER + TSCN_ENV_WIND_AT;
        let d = self.bytes;
        let axis = |at: usize| f32::from(i16::from_le_bytes([d[at], d[at + 1]])) / 32767.0;
        Some(crate::wind::Wind::of_scene(
            [axis(at), axis(at + 2)],
            rd_f32(d, at + 4),
            rd_f32(d, at + 8),
        ))
    }

    /// The top of node `i`'s box, when shadows land on it.
    pub fn receiver(&self, i: usize) -> Option<ShadowPlane> {
        let s = self.node_at(i) + SHADOW_AT;
        let d = self.bytes;
        (d[s + 1] != 0).then(|| {
            ShadowPlane::horizontal(rd_vec3(d, s + 8), rd_f32(d, s + 20), rd_f32(d, s + 24))
        })
    }

    /// Every receiver, in node order (`Renderer::set_shadow_receivers`).
    pub fn receivers(&self) -> impl Iterator<Item = ShadowPlane> + '_ {
        (0..self.node_count).filter_map(|i| self.receiver(i))
    }

    /// Node `i` (`i < node_count()`), decoded (strings borrowed).
    pub fn node(&self, i: usize) -> SceneNode {
        let d = self.bytes;
        let at = self.node_at(i);
        let name = self
            .string(rd_u32(d, at), rd_u32(d, at + 4))
            .expect("validated in parse");
        let tags = self
            .string(rd_u32(d, at + 8), rd_u32(d, at + 12))
            .expect("validated in parse");
        let matrix = node_matrix(d, at);
        let b = at + 64;
        let flags = rd_u32(d, b);
        let shading = match (flags >> 8) & 3 {
            1 => Shading::Flat,
            2 => Shading::Unlit,
            _ => Shading::Gouraud,
        };
        let surf = b + 88;
        let params = ModelParams {
            tint: rd_rgba(d, b + 8),
            emissive: rd_rgba(d, b + 12),
            shading,
            double_sided: flags & 4 != 0,
            anim: None,
            texture: (flags & 8 != 0).then(|| crate::render::SpriteId(rd_u32(d, b + 48))),
            gloss: d[surf],
            blend: match d[surf + 3] {
                1 => crate::render::Blend::Add,
                _ => crate::render::Blend::Alpha,
            },
            filter: match d[surf + 1] {
                1 => crate::render::TexFilter::Point,
                2 => crate::render::TexFilter::Bilinear,
                _ => crate::render::TexFilter::Default,
            },
            detail: (flags & 32 != 0).then(|| {
                crate::render::DetailTexture::new(
                    crate::render::SpriteId(rd_u32(d, surf + 4)),
                    d[surf + 2],
                )
            }),
            water: (flags & 64 != 0).then(|| {
                let w = surf + 8;
                crate::water::Water {
                    flow_speed: crate::math::Vec2::new(rd_f32(d, w), rd_f32(d, w + 4)),
                    detail_flow: crate::math::Vec2::new(rd_f32(d, w + 8), rd_f32(d, w + 12)),
                    wave_amplitude: rd_f32(d, w + 16),
                    wave_frequency: rd_f32(d, w + 20),
                    ripple_responsiveness: rd_f32(d, w + 24),
                }
            }),
            emissive_strength: strength_of(d[at + SHADOW_AT + 2]),
            metal: d[at + SHADOW_AT + 3],
            flags: crate::DrawFlags((flags >> 10) as u8 & 3 | ((flags >> 20) as u8) << 2),
            uv_scroll: if flags & (1 << 19 | 64) == 1 << 19 {
                let s = |k: usize| i16::from_le_bytes([d[surf + 8 + k], d[surf + 9 + k]]);
                crate::UvScroll([s(0), s(2)])
            } else {
                crate::UvScroll::NONE
            },
            shadow: {
                let s = at + SHADOW_AT;
                let radius = rd_f32(d, s + 4);
                match d[s] {
                    1 => ShadowCast::Blob { radius },
                    2 => ShadowCast::Mesh,
                    3 => ShadowCast::Auto {
                        blob_radius: radius,
                    },
                    _ => ShadowCast::None,
                }
            },
            ..ModelParams::DEFAULT
        };
        // The palette (v8, flag bit 18): the semantic slots' base colors.
        let params = ModelParams {
            palette: (flags & (1 << 18) != 0).then(|| {
                let p = at + ACCESS_AT + 16;
                [0, 4, 8, 12].map(|o| rd_rgba(d, p + o))
            }),
            ..params
        };
        let ph = at + PHYSICS_AT;
        let character = (flags & (1 << 16) != 0).then(|| Character {
            radius: rd_f32(d, ph + 8),
            height: rd_f32(d, ph + 12),
            max_slope_deg: rd_f32(d, ph + 16),
            step_height: rd_f32(d, ph + 20),
        });
        let lod_at = b + 52;
        let lod = self
            .data(
                rd_u32(d, lod_at),
                rd_u32(d, lod_at + 4) * LOD_RECORD_BYTES as u32,
            )
            .expect("validated in parse");
        let sound = (flags & 16 != 0).then(|| SoundSource {
            sound: SoundId(rd_u32(d, b + 60)),
            radius: rd_f32(d, b + 64),
            volume: rd_f32(d, b + 68),
        });
        let v = b + 72;
        let half = rd_vec3(d, v + 4);
        // (v22: the volume's `VisFlags` are the kind's high nibble; every
        // older writer left it 0.)
        let said = VisFlags(d[v + 1] >> 4);
        let ends = (d[v + 2], d[v + 3]);
        let vis = match (d[v + 1] & 0x0F, said.0) {
            (1, 0) => Some(VisVolume::Cell { half }),
            (1, _) => Some(VisVolume::Room { half, flags: said }),
            (2, 0) => Some(VisVolume::Portal {
                half,
                a: ends.0,
                b: ends.1,
            }),
            (2, _) => Some(VisVolume::Opening {
                half,
                a: ends.0,
                b: ends.1,
                flags: said,
            }),
            _ => None,
        };
        let g = at + GLOW_AT;
        let glow = (flags & 128 != 0).then(|| crate::post::Glow {
            sprite: crate::render::SpriteId(rd_u32(d, g)),
            radius: rd_f32(d, g + 4),
            color: rd_rgba(d, g + 8),
            mode: if d[g + 12] == 1 {
                crate::post::GlowMode::Always
            } else {
                crate::post::GlowMode::Baked
            },
        });
        // The accessibility block, borrowed from the blob when it holds a
        // semantic slot or an outline (flag bit17).
        let a = at + ACCESS_AT;
        let block: &'static [u8; NODE_ACCESS_BYTES] = d[a..a + NODE_ACCESS_BYTES]
            .try_into()
            .expect("validated in parse");
        let access =
            (flags & (1 << 17) != 0 || block[..16].iter().any(|&b| b != 0)).then_some(block);
        // The surfaces per submesh (v12), borrowed from the section.
        let surfaces = if self.env >= TSCN_ENV_V12_BYTES && flags & 1 != 0 {
            let bytes: &'static [u8] = self.bytes;
            tscn_surfaces(bytes, self.env, self.strings)
                .ok()
                .flatten()
                .and_then(|data| section_surfaces(data, i))
        } else {
            None
        };
        SceneNode {
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            mask: mask_of(self.masks(), i).and_then(core::num::NonZeroU32::new),
            surfaces,
            light: node_light(d, at),
            name,
            tags: Tags::Packed(tags),
            access,
            glow,
            cell: d[v],
            vis,
            lod: Lods::Packed(lod),
            sound,
            matrix,
            model: (flags & 1 != 0).then(|| ModelId(rd_u32(d, b + 4))),
            params,
            anim: (flags & 2 != 0).then(|| (ClipId(rd_u32(d, b + 16)), rd_f32(d, b + 20))),
            collider: node_collider(d, at),
            character,
        }
    }

    pub fn nodes(&self) -> impl Iterator<Item = SceneNode> + '_ {
        (0..self.node_count).map(|i| self.node(i))
    }

    /// First node named `name` (or whose path ends with `/name`).
    pub fn find(&self, name: &str) -> Option<SceneNode> {
        self.nodes().find(|n| name_matches(n.name, name))
    }
}

/// A node's light word (v16): the last bytes of its glow, 0 before.
fn node_light(d: &[u8], at: usize) -> u16 {
    let l = at + GLOW_AT + 14;
    u16::from_le_bytes([d[l], d[l + 1]])
}

fn name_matches(full: &str, name: &str) -> bool {
    full == name
        || (full.len() > name.len()
            && full.ends_with(name)
            && full.as_bytes()[full.len() - name.len() - 1] == b'/')
}

/// World boxes of every **solid** collider in `nodes`, written to `out`;
/// returns how many (stops at `out.len()`). Static level collision without
/// an [`crate::entity::EntityStore`].
pub fn solids(nodes: &[SceneNode], out: &mut [Aabb]) -> usize {
    let mut n = 0;
    for node in nodes {
        let Some(c) = node.collider.filter(|c| !c.trigger) else {
            continue;
        };
        if n == out.len() {
            break;
        }
        out[n] = c.world_aabb(&node.matrix);
        n += 1;
    }
    n
}

/// The level's collision: each solid collider in `nodes` as a [`Solid`]
/// (boxes, one-way boxes and ramps with their layers; round shapes as
/// their box), written to `out`; returns how many (stops at `out.len()`).
/// Feed it to a [`crate::physics::StaticWorld`] or the controller.
pub fn level_solids(nodes: &[SceneNode], out: &mut [Solid]) -> usize {
    let mut n = 0;
    for node in nodes {
        let Some(s) = node.collider.and_then(|c| c.world_solid(&node.matrix)) else {
            continue;
        };
        if n == out.len() {
            break;
        }
        out[n] = s;
        n += 1;
    }
    n
}

/// The trigger volumes of `nodes` (their index in `out` is the trigger id
/// a [`crate::physics::TriggerTracker`] reports); `names` gets the node
/// index of each. Returns how many.
pub fn level_triggers(nodes: &[SceneNode], out: &mut [Solid], names: &mut [u16]) -> usize {
    let mut n = 0;
    for (i, node) in nodes.iter().enumerate() {
        let Some(t) = node.collider.and_then(|c| c.world_trigger(&node.matrix)) else {
            continue;
        };
        if n == out.len() || n == names.len() {
            break;
        }
        out[n] = t;
        names[n] = i as u16;
        n += 1;
    }
    n
}

/// Draw every model node under `root`, animating clips at `time` seconds,
/// with LOD levels chosen for a camera at `eye` (pass `camera.eye`).
pub fn draw_nodes(
    renderer: &mut dyn Renderer,
    nodes: &[SceneNode],
    root: &Mat34,
    time: f32,
    eye: Vec3,
) {
    draw_nodes_in(renderer, nodes, root, time, eye, u64::MAX);
}

/// [`draw_nodes`] limited to the cells set in `visible` (a mask from
/// [`crate::vis::Cells::visible`]); nodes outside every cell always draw.
pub fn draw_nodes_in(
    renderer: &mut dyn Renderer,
    nodes: &[SceneNode],
    root: &Mat34,
    time: f32,
    eye: Vec3,
    visible: u64,
) {
    draw_nodes_with(renderer, nodes, root, time, eye, visible, &NodeAccess::NONE);
}

/// [`draw_nodes_in`] as the player's accessibility settings see it (issue
/// #96): semantic slots in their color-vision mode, and in high contrast
/// each outlined node's ring before it (one more unlit draw per node).
///
/// A material with maps is drawn as its texture, and the renderer says so
/// once: [`draw_nodes_surfaced`] and [`BakedScene::draw`] draw the maps.
pub fn draw_nodes_with(
    renderer: &mut dyn Renderer,
    nodes: &[SceneNode],
    root: &Mat34,
    time: f32,
    eye: Vec3,
    visible: u64,
    access: &NodeAccess,
) {
    let mut opts = NodeOpts {
        access,
        ..NodeOpts::none()
    };
    draw_each::<false>(renderer, nodes, root, time, eye, visible, &mut opts);
}

/// How a scene's nodes are seen: what [`draw_nodes_with`] takes one by one.
#[derive(Clone, Copy)]
pub struct NodeView<'a> {
    pub root: &'a Mat34,
    /// Seconds, for the clips.
    pub time: f32,
    /// The camera's place, for the levels of detail.
    pub eye: Vec3,
    /// The cells to draw ([`crate::vis::Cells::visible`]), `u64::MAX` for all.
    pub visible: u64,
    pub access: &'a NodeAccess<'a>,
}

/// [`draw_nodes_with`] whose materials have their maps (issue #365, ADR
/// 0121): `sets` is the scene's table ([`BakedScene::surface_sets`], or the
/// `surface_sets()` an exported scene's file has).
pub fn draw_nodes_surfaced(
    renderer: &mut dyn Renderer,
    nodes: &[SceneNode],
    view: &NodeView,
    sets: crate::SurfaceSets<'_>,
) {
    let mut opts = NodeOpts {
        access: view.access,
        sets,
        ..NodeOpts::none()
    };
    let (root, time, eye) = (view.root, view.time, view.eye);
    draw_each::<false>(renderer, nodes, root, time, eye, view.visible, &mut opts);
}

/// The mask blob of node `node` among a `PNTM` chunk's records.
pub fn mask_of(masks: &[[u8; 8]], node: usize) -> Option<u32> {
    let word =
        |r: &[u8; 8], at: usize| u32::from_le_bytes([r[at], r[at + 1], r[at + 2], r[at + 3]]);
    let node = u32::try_from(node).ok()?;
    let at = masks.binary_search_by_key(&node, |r| word(r, 0)).ok()?;
    Some(word(&masks[at], 4))
}

/// [`draw_nodes_in`] with all it may be told: the accessibility settings, the
/// materials' maps, and what each node drew last, so that levels of detail
/// neither flicker on their border nor jump where the target can fade them
/// ([`LodStates`]).
pub fn draw_nodes_opts(
    renderer: &mut dyn Renderer,
    nodes: &[SceneNode],
    root: &Mat34,
    time: f32,
    eye: Vec3,
    visible: u64,
    opts: &mut NodeOpts,
) {
    draw_each::<true>(renderer, nodes, root, time, eye, visible, opts);
}

/// [`draw_nodes_opts`]; what draws without states calls it with `REMEMBER`
/// false, and an image where nothing passes any has no code for them.
fn draw_each<const REMEMBER: bool>(
    renderer: &mut dyn Renderer,
    nodes: &[SceneNode],
    root: &Mat34,
    time: f32,
    eye: Vec3,
    visible: u64,
    opts: &mut NodeOpts,
) {
    let access = opts.access;
    // (No code for the sets on the consoles: their scenes hold none.)
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    let sets = opts.sets;
    // The quality's LOD bias (1 on the consoles), read once per call.
    let scales = (renderer.lod_bias(), renderer.lod_view());
    let fade = match REMEMBER {
        true => opts.lod.fade(renderer),
        false => (false, 0.0),
    };
    for (i, node) in nodes.iter().enumerate() {
        let state = match REMEMBER {
            true => opts.lod.levels.get_mut(i),
            false => None,
        };
        if !crate::vis::in_view(node.cell, visible) {
            if let Some(state) = state {
                *state = LodState::NEW;
            }
            continue;
        }
        // (A doorway's stand-in is the game's to draw, while its door waits.)
        if node.is_stand_in() {
            continue;
        }
        let (pick, level, from) =
            node.lod
                .step_at::<REMEMBER>(node.model, node.position() - eye, scales, state, fade);
        // Culled by distance; a marker without a model may still glow.
        if pick == LodPick::None && from.is_none() && (node.model.is_some() || node.glow.is_none())
        {
            continue;
        }
        let mut params = match node.access {
            Some(_) => semantic_params(&node.params, &node.semantic(), access.data, access.cvd),
            None => node.params,
        };
        // (An impostor reads no liquid and no toon surface: the plain form.)
        let plain = params.tint;
        // (No code for it on the consoles: their scenes hold none.)
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if from.is_some() || !matches!(pick, LodPick::Impostor(_)) {
            if let Some(liquid) = node.liquid() {
                params = liquid.over(renderer, &params);
            } else if let Some(toon) = node.toon() {
                params = toon.over(renderer, &params);
            } else if let Some(surface) = node.surface(sets) {
                params = surface.over(renderer, &params);
            } else if node.surface_name().is_some_and(|n| n != 0) {
                params.layers = crate::LayersId::UNNAMED;
            }
        }
        if let Some((clip, speed)) = node.anim {
            params.anim = Some(AnimRef::new(clip, time * speed));
        }
        let matrix = root.mul(&node.matrix);
        if access.high_contrast
            && let (Some(camera), Some(o), LodPick::Model(m)) =
                (access.camera, node.outline(), pick)
        {
            let ring = o.at(&matrix);
            ring.draw_posed(
                renderer,
                camera,
                m,
                &matrix,
                Material::VertexLit,
                params.anim,
            );
        }
        let placed = (&matrix, &params, plain, eye);
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if node.mask.is_some() {
            renderer.set_draw_mask(node.mask.map(core::num::NonZeroU32::get));
        }
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if let Some(f) = from {
            renderer.set_lod_fade(Some(f.fade(true)));
            node.draw_level(renderer, f.pick, f.level, sets, placed);
            renderer.set_lod_fade(Some(f.fade(false)));
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        let sets = crate::SurfaceSets::NONE;
        node.draw_level(renderer, pick, level, sets, placed);
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if from.is_some() {
            renderer.set_lod_fade(None);
        }
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if node.mask.is_some() {
            renderer.set_draw_mask(None);
        }
        if let Some(glow) = &node.glow {
            let at = Vec3::new(matrix.m[0][3], matrix.m[1][3], matrix.m[2][3]);
            crate::post::draw_glow(renderer, glow, at);
        }
    }
}

impl SceneNode {
    /// Draws one level: a mesh under the node's own materials when it has its
    /// submeshes (the model itself, or a level made from it), an impostor in
    /// its plain tint, or nothing.
    fn draw_level(
        &self,
        renderer: &mut dyn Renderer,
        pick: LodPick,
        level: u8,
        sets: crate::SurfaceSets<'_>,
        (matrix, params, plain, eye): (&Mat34, &ModelParams, Color, Vec3),
    ) {
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        let _ = sets;
        let m = match pick {
            LodPick::Model(m) => m,
            LodPick::Impostor(imp) => return imp.draw(renderer, matrix, eye, plain),
            LodPick::None => return,
        };
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        let cutoff = self.alpha_cutoff();
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if let Some(c) = cutoff {
            renderer.set_alpha_cutoff(Some(c));
        }
        // (Another model written by hand as a level draws with `params`.)
        let own = level == 0 || Some(m) == self.model || self.lod.reach(level as usize - 1) > 0.0;
        #[allow(unused_mut)]
        let mut surfaces = self.submesh_surfaces().filter(|_| own);
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if let Some(s) = &mut surfaces {
            s.intern(renderer, sets);
        }
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        renderer.set_draw_lod(crate::LodTag::level(level));
        match surfaces {
            Some(set) => renderer.draw_model_submeshes(
                m,
                matrix,
                Material::VertexLit,
                params,
                set.as_slice(),
            ),
            _ => renderer.draw_model_matrix(m, matrix, Material::VertexLit, params),
        }
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        renderer.set_draw_lod(crate::LodTag::BASE);
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if cutoff.is_some() {
            renderer.set_alpha_cutoff(None);
        }
    }
}

/// First node whose name path is `name` or ends with `/name`.
pub fn find<'a>(nodes: &'a [SceneNode], name: &str) -> Option<&'a SceneNode> {
    nodes.iter().find(|n| name_matches(n.name, name))
}

/// Nodes carrying `tag`.
pub fn with_tag<'a>(nodes: &'a [SceneNode], tag: &'a str) -> impl Iterator<Item = &'a SceneNode> {
    nodes.iter().filter(move |n| n.has_tag(tag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vis::NO_CELL;

    const NODES: &[SceneNode] = &[
        SceneNode {
            name: "house/door",
            tags: Tags::List(&["door"]),
            matrix: Mat34::IDENTITY,
            model: None,
            params: ModelParams::DEFAULT,
            anim: None,
            collider: None,
            lod: Lods::NONE,
            sound: None,
            cell: NO_CELL,
            vis: None,
            glow: None,
            character: None,
            access: None,
            surfaces: None,
            light: 0,
            mask: None,
        },
        SceneNode {
            name: "spawn",
            tags: Tags::List(&["spawn"]),
            matrix: Mat34 {
                m: [
                    [1.0, 0.0, 0.0, 3.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, -2.0],
                ],
            },
            model: None,
            params: ModelParams::DEFAULT,
            anim: None,
            collider: None,
            lod: Lods::NONE,
            sound: None,
            cell: NO_CELL,
            vis: None,
            glow: None,
            character: None,
            access: None,
            surfaces: None,
            light: 0,
            mask: None,
        },
    ];

    #[test]
    fn find_by_name_or_leaf_and_by_tag() {
        assert_eq!(find(NODES, "door").unwrap().name, "house/door");
        assert_eq!(find(NODES, "house/door").unwrap().name, "house/door");
        assert!(find(NODES, "oor").is_none(), "leaf match must align on `/`");
        assert_eq!(
            find(NODES, "spawn").unwrap().position(),
            Vec3::new(3.0, 0.0, -2.0)
        );
        assert_eq!(with_tag(NODES, "door").count(), 1);
    }

    #[test]
    fn solids_skip_triggers() {
        let mut nodes = [NODES[0], NODES[1]];
        nodes[0].collider = Some(Collider::solid_box(Vec3::ONE));
        nodes[1].collider = Some(Collider {
            trigger: true,
            ..Collider::solid_box(Vec3::ONE)
        });
        let mut out = [Aabb::EMPTY; 4];
        assert_eq!(solids(&nodes, &mut out), 1);
        assert_eq!(out[0].max, Vec3::ONE);
        assert_eq!(
            nodes[1].world_aabb().unwrap().min,
            Vec3::new(2.0, -1.0, -3.0)
        );
    }

    #[test]
    fn packed_tags() {
        let t = Tags::Packed("coin\nshiny");
        assert!(t.contains("coin") && t.contains("shiny") && !t.contains("coi"));
        assert_eq!(t.iter().count(), 2);
        assert!(Tags::Packed("").is_empty() && Tags::NONE.is_empty());
        assert!(!Tags::Packed("").contains(""));
    }

    /// Hand-built TSCN with one node (the writer lives in `trino-scene`,
    /// whose tests round-trip real scenes through this reader).
    fn tscn() -> &'static [u8] {
        let mut b = std::vec::Vec::new();
        b.extend_from_slice(TSCN_MAGIC);
        b.extend_from_slice(&TSCN_VERSION.to_le_bytes());
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&[10, 20, 30, 0]);
        let f = |b: &mut std::vec::Vec<u8>, v: &[f32]| {
            for x in v {
                b.extend_from_slice(&x.to_le_bytes());
            }
        };
        f(&mut b, &[0.0, 1.0, -5.0, 0.0, 0.0, 0.0, 1.0]); // camera
        f(&mut b, &[0.0, -1.0, 0.0, 0.5]); // light dir + ambient
        b.extend_from_slice(&[255, 255, 255, 255, 200, 200, 255, 255, 1, 2, 3, 255]);
        f(&mut b, &[5.0, 20.0]);
        // Shadows on: tier_max blob, map 512, 30 m, softness 90, color.
        b.extend_from_slice(&[1, 1]);
        b.extend_from_slice(&512u16.to_le_bytes());
        f(&mut b, &[30.0]);
        b.extend_from_slice(&[90, 0, 0, 0, 10, 20, 30, 120]);
        b.extend_from_slice(&[0; 8]); // no physics section
        assert_eq!(b.len(), TSCN_HEADER + TSCN_ENV_BYTES);
        // name "a/door" @0 (6), tags "door\nx" @6 (6)
        for v in [0u32, 6, 6, 6] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        f(
            &mut b,
            &[1.0, 0.0, 0.0, 3.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, -2.0],
        );
        let flags: u32 = 1 | 2 | (2 << 8) | (1 << 12) | (1 << 15);
        b.extend_from_slice(&flags.to_le_bytes());
        b.extend_from_slice(&7u32.to_le_bytes()); // model
        b.extend_from_slice(&[255, 0, 0, 255, 0, 0, 0, 255]); // tint, emissive
        b.extend_from_slice(&9u32.to_le_bytes()); // clip
        f(&mut b, &[2.0, 0.5, 1.0, 0.5, 0.0, 1.0, 0.0]);
        b.extend_from_slice(&0u32.to_le_bytes()); // texture (flag off)
        b.extend_from_slice(&12u32.to_le_bytes()); // LOD records at 12
        b.extend_from_slice(&1u32.to_le_bytes()); // one level
        b.extend_from_slice(&[0; 12]); // sound (flag off)
        b.extend_from_slice(&[3, 2, 1, 4]); // cell 3, portal 1 <-> 4
        f(&mut b, &[0.5, 1.0, 0.25]);
        b.extend_from_slice(&[40, 1, 0, 1, 0, 0, 0, 0]); // gloss 40, point, no detail, add
        f(&mut b, &[0.5, -0.25, 0.1, 0.2, 0.05, 0.6, 1.5]); // water (flag bit6 off)
        // Casts a 0.4 m blob (auto), receives: a 2 x 1 top at (3, 1, -2).
        b.extend_from_slice(&[3, 1, 0, 0]);
        f(&mut b, &[0.4, 3.0, 1.0, -2.0, 1.0, 0.5]);
        // Glow (v6, flag bit7 off).
        b.extend_from_slice(&[0; TSCN_GLOW_BYTES]);
        // Physics (v7): layer 4, not one-way, no character.
        b.extend_from_slice(&[4, 0, 0, 0]);
        b.extend_from_slice(&[0; TSCN_PHYSICS_BYTES - 4]);
        // Access (v8): slot 2 semantic, no palette (flag bit18 off) nor
        // outline (bit17 off).
        for id in [0u32, 0xAB, 0, 0] {
            b.extend_from_slice(&id.to_le_bytes());
        }
        b.extend_from_slice(&[0; TSCN_ACCESS_BYTES - 16]);
        b.extend_from_slice(b"a/doordoor\nx");
        f(&mut b, &[30.0]);
        b.extend_from_slice(&0u32.to_le_bytes()); // culled beyond 30
        b.extend_from_slice(&[0; LOD_RECORD_BYTES - 8]); // not an impostor
        std::boxed::Box::leak(b.into_boxed_slice())
    }

    #[test]
    fn baked_scene_reads_every_field() {
        let s = BakedScene::parse(tscn()).unwrap();
        assert_eq!(s.node_count(), 1);
        assert_eq!(s.clear(), Color::rgb(10, 20, 30));
        assert_eq!(s.camera().eye, Vec3::new(0.0, 1.0, -5.0));
        assert_eq!(s.light().fog.far, 20.0);
        let n = s.find("door").unwrap();
        assert_eq!(n.name, "a/door");
        assert!(n.has_tag("door") && n.has_tag("x"));
        assert_eq!(n.position(), Vec3::new(3.0, 0.0, -2.0));
        assert_eq!(n.model, Some(ModelId(7)));
        assert_eq!(n.params.shading, Shading::Unlit);
        assert_eq!(n.params.gloss, 40);
        assert_eq!(n.params.filter, crate::render::TexFilter::Point);
        assert_eq!(
            n.params.blend,
            crate::render::Blend::Add,
            "the once reserved byte"
        );
        assert_eq!(n.params.detail, None);
        assert_eq!(n.params.water, None, "flag bit6 off");
        assert_eq!(n.anim, Some((ClipId(9), 2.0)));
        let c = n.collider.unwrap();
        assert!(c.trigger);
        assert_eq!(
            c.shape,
            Shape::Box {
                half: Vec3::new(0.5, 1.0, 0.5)
            }
        );
        assert_eq!(c.offset, Vec3::new(0.0, 1.0, 0.0));
        assert_eq!((c.layer, c.one_way, n.character), (4, false, None));
        // v8: one semantic slot, no palette, no outline.
        assert_eq!(
            (n.semantic(), n.params.palette, n.outline()),
            ([0, 0xAB, 0, 0], None, None)
        );
        // LOD: model 7 up close, nothing beyond 30 units.
        assert_eq!(n.model_from(Vec3::new(3.0, 0.0, 0.0)), Some(ModelId(7)));
        assert_eq!(n.model_from(Vec3::new(3.0, 0.0, 40.0)), None);
        assert_eq!(n.cell, 3);
        assert_eq!(
            n.vis,
            Some(VisVolume::Portal {
                half: Vec3::new(0.5, 1.0, 0.25),
                a: 1,
                b: 4
            })
        );
        assert_eq!(n.params.shadow, ShadowCast::Auto { blob_radius: 0.4 });
        let sh = s.shadows().unwrap();
        assert_eq!(sh.tier_max, ShadowTier::Blob);
        assert_eq!((sh.map_size, sh.distance, sh.softness), (512, 30.0, 90));
        assert_eq!(sh.color, Color::rgba(10, 20, 30, 120));
        let r: std::vec::Vec<ShadowPlane> = s.receivers().collect();
        assert_eq!(
            r,
            [ShadowPlane::horizontal(Vec3::new(3.0, 1.0, -2.0), 1.0, 0.5)]
        );
    }

    #[test]
    fn lod_selection() {
        const IMP: Impostor = Impostor {
            sprite: crate::render::SpriteId(5),
            views: 8,
            cols: 4,
            tile: 16,
            size: 3.0,
            center: Vec3::new(0.0, 1.5, 0.0),
        };
        const LEVELS: &[LodLevel] = &[
            LodLevel::model(10.0, Some(ModelId(2))),
            LodLevel::impostor(20.0, IMP),
            LodLevel::model(40.0, None),
        ];
        let lods = Lods::List(LEVELS);
        assert_eq!(lods.select(Some(ModelId(1)), 5.0 * 5.0), Some(ModelId(1)));
        assert_eq!(lods.select(Some(ModelId(1)), 10.0 * 10.0), Some(ModelId(2)));
        assert_eq!(
            lods.pick(Some(ModelId(1)), 25.0 * 25.0),
            LodPick::Impostor(IMP)
        );
        assert_eq!(lods.select(Some(ModelId(1)), 25.0 * 25.0), None);
        assert_eq!(lods.pick(Some(ModelId(1)), 50.0 * 50.0), LodPick::None);
        assert_eq!(Lods::NONE.select(Some(ModelId(1)), 1e9), Some(ModelId(1)));
        let mut packed = std::vec::Vec::new();
        for l in LEVELS {
            packed.extend_from_slice(&l.distance.to_le_bytes());
            packed.extend_from_slice(&l.model.map_or(0, |m| m.0).to_le_bytes());
            let i = l.impostor;
            packed.extend_from_slice(&i.map_or(0, |i| i.sprite.0).to_le_bytes());
            let i = i.unwrap_or(Impostor {
                sprite: crate::render::SpriteId(0),
                views: 0,
                cols: 0,
                tile: 0,
                size: 0.0,
                center: Vec3::ZERO,
            });
            packed.extend_from_slice(&[i.views, i.cols]);
            packed.extend_from_slice(&i.tile.to_le_bytes());
            for v in [i.size, i.center.x, i.center.y, i.center.z] {
                packed.extend_from_slice(&v.to_le_bytes());
            }
        }
        let packed: &'static [u8] = std::boxed::Box::leak(packed.into_boxed_slice());
        let p = Lods::Packed(packed);
        assert_eq!(p.len(), 3);
        assert!(p.iter().eq(lods.iter()));
    }

    #[test]
    fn baked_scene_rejects_bad_blobs() {
        let good = tscn();
        assert_eq!(
            BakedScene::parse(&good[..40]).unwrap_err(),
            SceneError::Truncated
        );
        let mut bad = good.to_vec();
        bad[0] = b'X';
        let bad: &'static [u8] = std::boxed::Box::leak(bad.into_boxed_slice());
        assert_eq!(BakedScene::parse(bad).unwrap_err(), SceneError::BadMagic);
        // Name length past the string table.
        let mut bad = good.to_vec();
        let at = TSCN_HEADER + TSCN_ENV_BYTES + 4;
        bad[at..at + 4].copy_from_slice(&999u32.to_le_bytes());
        let bad: &'static [u8] = std::boxed::Box::leak(bad.into_boxed_slice());
        assert_eq!(BakedScene::parse(bad).unwrap_err(), SceneError::BadString);
    }
}
