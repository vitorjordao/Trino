//! # trino-scene
//!
//! Trino's authored-content formats — **scenes, prefabs and materials** —
//! as versioned, human-readable RON. Text on purpose: every file diffs and
//! merges in PRs, an AI agent can write it, and the editor hot-reloads it.
//!
//! | File | Logical path | Type |
//! |---|---|---|
//! | `scenes/<name>.scene.ron` | — | [`Scene`] |
//! | `prefabs/<name>.prefab.ron` | `prefabs/<name>` | [`Prefab`] |
//! | `assets/materials/<name>.material.ron` | `materials/<name>` | [`MaterialDef`] |
//!
//! Scenes are entity trees (`children` nest, like Blender's outliner).
//! An entity can draw a sprite, a model (+ material), and/or **instance a
//! prefab** — a linked copy: editing the prefab file updates every instance
//! live; per-instance [`Override`]s tweak children without unlinking;
//! [`Library::unpack`] makes an instance real (Blender's "make instances
//! real").
//!
//! [`resolve`] flattens a scene + library into a draw list (what the editor
//! viewport renders); [`codegen`] turns it into `no_std` Rust data so console
//! games can ship editor-made scenes, and [`bake`] into a `TSCN` blob that
//! games load at runtime (`trino_core::scene::BakedScene`).
//!
//! ## Versioning contract
//!
//! - `version` is the first field of every file.
//! - Loaders accept the current version and migrate older ones
//!   ([`Scene::from_ron`] migrates v1 → v2).
//! - Removing/renaming a field or changing its meaning bumps the version
//!   and adds a migration. Adding an optional field with a default does not.

pub mod access;
pub mod anim;
pub mod art;
pub mod authored;
pub mod bake;
pub mod budget;
mod carried;
pub mod changes;
pub mod clip;
pub mod codegen;
pub mod curve;
mod edit;
pub mod face;
pub mod foliage;
pub mod follow;
pub mod i18n;
pub mod kit;
pub mod lamp;
pub mod level;
pub mod library;
pub mod liquid;
mod listed;
mod lod;
pub mod material;
pub mod palette;
pub use palette::{PaletteDef, PaletteTintDef, PaletteUse};
pub mod physics;
pub mod platform;
pub mod prefab;
pub mod props;
mod replace;
pub mod resolve;
pub mod run;
pub mod schema;
pub mod search;
pub mod services;
mod splice;
pub use splice::lost_comments;
pub mod steam;
pub mod story;
pub mod surface;
pub mod tags;
pub mod tally;
pub mod toon;
pub mod trim;
pub mod tuning;
pub mod ui;

pub use authored::{Authored, AuthoredEntity, authored};
pub use carried::{CameraComponent, ParticlesComponent, carried_problems};
pub use changes::{Change, Changed, Given, prefab_as_scene};
pub use edit::{Edited, Opened};
pub use lamp::{LampShadowDef, LightComponent, LightKindDef};
pub use library::{Library, ModelBounds, ModelLod, PrefabVariant};
pub use liquid::{LiquidDef, LiquidPlaneDef, LiquidReadDef, LiquidWaveDef};
pub use lod::{LodDraw, LodItem, LodNow, auto_level, auto_levels, auto_start};
pub use material::{BlendDef, DetailDef, FilterDef, MaterialDef, ShadingDef, WaterDef, WrapDef};
pub use platform::{PlatformVariants, Target, Variant};
pub use prefab::{
    BlockOverride, ColliderOverride, Override, Prefab, PrefabInstance, Swap, TransformOverride,
};
pub use props::{BlockRef, CurveProp, NodeProps, PropField, PropType, PropValue, PropsComponent};
pub use replace::Replaced;
pub use resolve::{
    DrawItem, Resolved, resolve, resolve_environment, resolve_for, resolve_into, resolve_part,
    resolve_without_into,
};
pub use surface::{LayerBlendDef, LayerDef, LayersDef, MapsDef, ParallaxDef, ProjectionDef};
pub use toon::{HullOutlineDef, OutlineWidthDef, RampBiasDef, RampDef};

use serde::{Deserialize, Serialize};
use trino_core::SpriteId;

/// v17: the other files a level is in (`parts`, issue #337, ADR 0105).
/// v18: the art of epic #381: `environment.shadows.cascades` and
/// `cascade_split` (issue #379, ADR 0135).
/// v16: what an instance changes in its prefab grows: a part's model and light,
/// parts it removes and adds (issue #334, ADR 0103).
/// v15: a particle effect and a camera on an entity (`particles`, `camera`,
/// issue #339, ADR 0107). v14: more types of field in the blocks (issue #326, ADR 0098): `Enum`,
/// `Flags`, `Struct`, `Block`, `Curve`.
/// v18: the environment fields of issue #381 ([`art`]: `static`, `merge`,
/// `proxy`, `decal`, `paint`, `auto_masks`, `kit`, `run`, `loosen`,
/// `foliage`, `ground`, `lod: Auto` and their platform choices). v17: a level's
/// `parts` (issue #337). v13: several blocks of props on an entity, each on or off (`blocks`, issue
/// #325, ADR 0097). v12: an exact rotation beside the angles (`transform.quat`, issue #327,
/// ADR 0096). v11: what a prefab instance can change in a part grows (its place, its
/// shadow, its collider: issue #175, ADR 0092). v10: a `light` on an entity (issue #176, ADR 0088). v9: typed game data on entities (`props`, issue #174, ADR 0053): a
/// `kind` and typed fields with references to other entities. v7: shadows (issue #57, ADR 0025): `environment.shadows` and an entity's
/// `shadow` (what its model casts, whether its top receives). v6: asset
/// groups (issue #56): `requires`, the groups the scene needs
/// loaded (`["boot"]` for every older file), and a cell's `groups`, what an
/// interior streams in as the cell comes into view. v5: the consoles'
/// hardware tiers (issue #54): `n64_expanded` and
/// `n3ds_new` variants and LOD starts, which follow their console's when
/// unset. v4: the Web (issue #47) as a fourth platform: a `web` variant and a
/// `web` LOD start, which follow the PC's when unset. v3 added per-platform
/// variants (`platforms`, see [`platform`]); v2 added 3D transforms
/// (degrees), nested children, models, prefab instances and the
/// environment. v1 (2D-only, flat) to v11 are migrated on load.
///
/// v3 to v6 only add fields, but they change what a scene *means* per
/// target: an engine that ignored `platforms` would ship the PC model to a
/// console without a word, and one that ignored `web` would drop the Web's
/// own choices when it saves (as one that ignored the tiers would drop
/// theirs, or one that ignored `requires` a level's groups). The bump makes
/// such an engine refuse the file instead.
///
/// A file is written with the **lowest version that holds it**, from
/// [`SCENE_BASE_VERSION`] up ([`Scene::file_version`]): a scene that uses
/// nothing newer is written as it was, and an engine from before still opens
/// it.
pub const SCENE_VERSION: u32 = 18;

/// The version of a scene that uses nothing a later one added.
pub const SCENE_BASE_VERSION: u32 = 11;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Scene {
    pub version: u32,
    pub name: String,
    /// The asset groups the scene needs loaded (issue #56, ADR 0022):
    /// `boot` (always resident) plus a level's own. `cargo xtask assets
    /// check` holds every asset the scene draws to one of them; the memory
    /// report and strict mode count them together.
    #[serde(default = "boot_only")]
    pub requires: Vec<String>,
    /// The other files of the level (issue #337, ADR 0105): each a scene in
    /// this one's folder or below it, `valley/north` for
    /// `valley/north.scene.ron`. [`Scene::load`] joins them and leaves this
    /// empty; [`Scene::from_ron`] reads one file, see [`level`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    #[serde(default)]
    pub environment: Environment,
    #[serde(default)]
    pub entities: Vec<Entity>,
}

/// Camera, light, fog and ambient occlusion of a scene — maps 1:1 onto
/// `trino_core::{Camera3, Light, Fog, AmbientOcclusion}`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Environment {
    #[serde(default = "default_clear")]
    pub clear: [u8; 3],
    #[serde(default)]
    pub camera: CameraDef,
    #[serde(default)]
    pub light: LightDef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fog: Option<FogDef>,
    /// Screen-space ambient occlusion (PC native; consoles use the AO
    /// baked into model vertex colors — `trino_core::ao`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ao: Option<AmbientOcclusionDef>,
    /// The linear-light tier (`trino_core::lit`, ADR 0067): the sun, the
    /// ambient and the shadow map worked out per pixel in linear light on
    /// the PC and the Web. The consoles ignore it and keep `light`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linear_light: Option<LinearLightDef>,
    /// Which translucent draws blend in linear light on the PC and the Web
    /// (`trino_core::lit::LinearBlend`, ADR 0068). It needs no
    /// `linear_light`; the consoles ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linear_blend: Option<LinearBlendDef>,
    /// Shadows (`trino_core::shadow`, ADR 0025): each target draws its own
    /// tier (a blob on the N64, the caster's shape on the 3DS, a shadow
    /// map on the PC and the Web), capped by `tier_max`. Entities cast and
    /// receive through their `shadow` component.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadows: Option<ShadowsDef>,
    /// Stereoscopic 3D (`trino_core::stereo`, issue #63): the 3DS top
    /// screen draws one picture per eye while its 3D slider is up; every
    /// other target ignores it (the PC's 3DS profile previews it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stereo: Option<StereoDef>,
    /// Post-processing (`trino_core::post`, issue #64): exposure, tonemap,
    /// bloom, a grading LUT, vignette, grain on the PC and the Web; the
    /// consoles get the LUT baked into their colors (`bake_grading` on the
    /// scene's manifest entry, `grading` on its models) and `glow` halos for
    /// bloom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<PostDef>,
    /// The wind (`trino_core::wind`, issue #374): what plants and flags
    /// move in on the PC and the Web. The consoles draw them still.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wind: Option<WindDef>,
}

/// A scene's wind: `wind: Some(())` is a light breeze along +X.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WindDef {
    /// Where it blows, on the XZ plane `(x, z)`; any length above 0.
    pub direction: (f32, f32),
    /// How far a plant leans: about `strength * 2 / 3` metres at 1 m above
    /// its root; 0 to 4.
    pub strength: f32,
    /// 0 (steady) to 1 (from calm to twice as strong).
    pub gust: f32,
}

impl Default for WindDef {
    fn default() -> Self {
        let breeze = trino_core::wind::Wind::BREEZE;
        WindDef {
            direction: (breeze.direction.x, breeze.direction.y),
            strength: breeze.strength,
            gust: breeze.gust,
        }
    }
}

impl WindDef {
    pub fn core(&self) -> trino_core::wind::Wind {
        let direction = [self.direction.0, self.direction.1];
        trino_core::wind::Wind::of_scene(direction, self.strength, self.gust)
    }

    /// What is wrong with it, naming the field.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let (x, z) = self.direction;
        if !(x.is_finite() && z.is_finite() && (x != 0.0 || z != 0.0)) {
            out.push(format!(
                "`environment.wind` direction ({x}, {z}) points nowhere"
            ));
        }
        let most = trino_core::wind::Wind::MAX_STRENGTH;
        if !(0.0..=most).contains(&self.strength) {
            let s = self.strength;
            out.push(format!(
                "`environment.wind` strength {s} is outside 0..={most}"
            ));
        }
        if !(0.0..=1.0).contains(&self.gust) {
            let g = self.gust;
            out.push(format!("`environment.wind` gust {g} is outside 0..=1"));
        }
        out
    }
}

fn default_clear() -> [u8; 3] {
    [24, 26, 40]
}

impl Default for Environment {
    fn default() -> Self {
        Environment {
            clear: default_clear(),
            camera: CameraDef::default(),
            light: LightDef::default(),
            fog: None,
            ao: None,
            linear_light: None,
            linear_blend: None,
            shadows: None,
            stereo: None,
            post: None,
            wind: None,
        }
    }
}

/// A scene's post-processing ([`trino_core::PostSettings`]). Every field
/// has a default (the neutral stack), so `post: ()` is a valid start;
/// `enabled: false` keeps the tuning while turning it off.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PostDef {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Multiplies linear light before the tonemap (1 = none).
    #[serde(default = "one")]
    pub exposure: f32,
    #[serde(default)]
    pub tonemap: TonemapDef,
    /// Light spilling around the brightest pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bloom: Option<BloomDef>,
    /// A LUT (`luts/<name>`, a `[luts.*]` asset) graded through after the
    /// tonemap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grading: Option<String>,
    /// A second LUT the grading mixes toward by `grading_mix` (Bongo-Kart
    /// #181; PC and Web: the consoles' bake grades by `grading`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grading_to: Option<String>,
    /// 0..=1: the weight of `grading_to`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub grading_mix: f32,
    /// Darkens the corners, 0..=1.
    #[serde(default)]
    pub vignette: f32,
    /// Film grain, 0..=1.
    #[serde(default)]
    pub grain: f32,
    /// Bits a pixel of the 3D takes under the stack: `Bits64` (the
    /// default) or `Bits32`, half the memory traffic with coarser steps and
    /// no alpha (PC and Web).
    #[serde(default, skip_serializing_if = "PrecisionDef::is_default")]
    pub precision: PrecisionDef,
}

/// [`trino_core::ScenePrecision`] in files.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PrecisionDef {
    #[default]
    Bits64,
    Bits32,
}

impl PrecisionDef {
    pub const ALL: [PrecisionDef; 2] = [PrecisionDef::Bits64, PrecisionDef::Bits32];

    fn is_default(&self) -> bool {
        *self == PrecisionDef::default()
    }

    pub const fn core(self) -> trino_core::ScenePrecision {
        match self {
            PrecisionDef::Bits64 => trino_core::ScenePrecision::Bits64,
            PrecisionDef::Bits32 => trino_core::ScenePrecision::Bits32,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            PrecisionDef::Bits64 => "64 bits",
            PrecisionDef::Bits32 => "32 bits",
        }
    }
}

impl Default for PostDef {
    fn default() -> Self {
        PostDef {
            enabled: true,
            exposure: 1.0,
            tonemap: TonemapDef::None,
            bloom: None,
            grading: None,
            grading_to: None,
            grading_mix: 0.0,
            vignette: 0.0,
            grain: 0.0,
            precision: PrecisionDef::Bits64,
        }
    }
}

impl PostDef {
    /// The engine settings, enabled or not (clamped).
    pub fn core(&self) -> trino_core::PostSettings {
        trino_core::PostSettings {
            exposure: self.exposure,
            tonemap: self.tonemap.core(),
            bloom: self.bloom.map(|b| b.core()),
            grading: self.grading.as_deref().map(trino_core::LutId::of),
            grading_to: self.grading_to.as_deref().map(trino_core::LutId::of),
            grading_mix: self.grading_mix,
            vignette: self.vignette,
            grain: self.grain,
            precision: self.precision.core(),
        }
        .clamped()
    }
}

/// [`trino_core::Tonemap`] in files.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TonemapDef {
    #[default]
    None,
    Reinhard,
    Aces,
    AgX,
    Neutral,
}

impl TonemapDef {
    pub const ALL: [TonemapDef; 5] = [
        TonemapDef::None,
        TonemapDef::Reinhard,
        TonemapDef::Aces,
        TonemapDef::AgX,
        TonemapDef::Neutral,
    ];

    pub fn core(self) -> trino_core::Tonemap {
        match self {
            TonemapDef::None => trino_core::Tonemap::None,
            TonemapDef::Reinhard => trino_core::Tonemap::Reinhard,
            TonemapDef::Aces => trino_core::Tonemap::Aces,
            TonemapDef::AgX => trino_core::Tonemap::AgX,
            TonemapDef::Neutral => trino_core::Tonemap::Neutral,
        }
    }
}

/// [`trino_core::Bloom`] in files; `bloom: ()` takes the defaults.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BloomDef {
    #[serde(default = "default_bloom_threshold")]
    pub threshold: f32,
    #[serde(default = "default_bloom_intensity")]
    pub intensity: f32,
    #[serde(default = "default_bloom_radius")]
    pub radius: f32,
}

fn default_bloom_threshold() -> f32 {
    trino_core::Bloom::DEFAULT.threshold
}
fn default_bloom_intensity() -> f32 {
    trino_core::Bloom::DEFAULT.intensity
}
fn default_bloom_radius() -> f32 {
    trino_core::Bloom::DEFAULT.radius
}

impl Default for BloomDef {
    fn default() -> Self {
        BloomDef {
            threshold: default_bloom_threshold(),
            intensity: default_bloom_intensity(),
            radius: default_bloom_radius(),
        }
    }
}

impl BloomDef {
    pub fn core(&self) -> trino_core::Bloom {
        trino_core::Bloom {
            threshold: self.threshold,
            intensity: self.intensity,
            radius: self.radius,
        }
    }
}

/// A halo around an entity ([`trino_core::Glow`], issue #64): the
/// consoles' bloom, a soft billboard at the entity's position. `glow: ()`
/// is a white 0.5 m halo of the engine's `sprites/glow`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GlowComponent {
    /// Half the halo's side, world units.
    #[serde(default = "default_glow_radius")]
    pub radius: f32,
    /// Multiplies the sprite; alpha is the strength.
    #[serde(default = "white")]
    pub color: [u8; 4],
    /// The halo's sprite (default: the engine's `sprites/glow`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite: Option<String>,
    /// `Baked`: only where the target has no bloom (the consoles and the
    /// PC's console profiles); `Always`: everywhere.
    #[serde(default)]
    pub mode: GlowModeDef,
}

fn default_glow_radius() -> f32 {
    0.5
}

impl Default for GlowComponent {
    fn default() -> Self {
        GlowComponent {
            radius: default_glow_radius(),
            color: white(),
            sprite: None,
            mode: GlowModeDef::Baked,
        }
    }
}

/// [`trino_core::GlowMode`] in files.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GlowModeDef {
    #[default]
    Baked,
    Always,
}

impl GlowComponent {
    pub fn core(&self) -> trino_core::Glow {
        let c = self.color;
        trino_core::Glow {
            sprite: self
                .sprite
                .as_deref()
                .map_or(trino_core::Glow::SPRITE, |s| {
                    trino_core::SpriteId(trino_core::asset_id(s))
                }),
            radius: self.radius.max(0.0),
            color: trino_core::Color::rgba(c[0], c[1], c[2], c[3]),
            mode: match self.mode {
                GlowModeDef::Baked => trino_core::GlowMode::Baked,
                GlowModeDef::Always => trino_core::GlowMode::Always,
            },
        }
    }
}

/// A scene's stereo 3D ([`trino_core::StereoSettings`]). Every field has a
/// default, so `stereo: ()` is a valid start; `enabled: false` keeps the
/// tuning while turning it off.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StereoDef {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Distance between the eyes at the full 3D slider, world units
    /// (meters: 0.06 is a person's).
    #[serde(default = "default_stereo_separation")]
    pub max_separation: f32,
    /// The view depth with zero parallax (the screen's plane), world units:
    /// nearer pops out, farther sinks in.
    #[serde(default = "default_stereo_convergence")]
    pub convergence: f32,
    /// `Auto` drops to one eye for the frames that miss `budget_us`;
    /// `Always` keeps two.
    #[serde(default)]
    pub policy: StereoPolicyDef,
    /// The frame time `Auto` holds stereo frames to, microseconds.
    #[serde(default = "default_stereo_budget")]
    pub budget_us: u32,
}

/// [`trino_core::StereoPolicy`] in files.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StereoPolicyDef {
    #[default]
    Auto,
    Always,
}

fn default_stereo_separation() -> f32 {
    0.06
}
fn default_stereo_convergence() -> f32 {
    4.0
}
fn default_stereo_budget() -> u32 {
    trino_core::StereoSettings::OFF.budget_us
}

impl Default for StereoDef {
    fn default() -> Self {
        StereoDef {
            enabled: true,
            max_separation: default_stereo_separation(),
            convergence: default_stereo_convergence(),
            policy: StereoPolicyDef::Auto,
            budget_us: default_stereo_budget(),
        }
    }
}

impl StereoDef {
    /// The engine settings, enabled or not (separation and convergence
    /// kept positive).
    pub fn core(&self) -> trino_core::StereoSettings {
        trino_core::StereoSettings {
            enabled: self.enabled,
            max_separation: self.max_separation.max(0.0),
            convergence: self.convergence.max(0.01),
            policy: match self.policy {
                StereoPolicyDef::Auto => trino_core::StereoPolicy::Auto,
                StereoPolicyDef::Always => trino_core::StereoPolicy::Always,
            },
            budget_us: self.budget_us.max(1),
            slider: None,
        }
    }
}

/// The game camera the scene starts with (the editor orbits freely).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct CameraDef {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    /// Vertical field of view, degrees.
    pub fov: f32,
}

impl Default for CameraDef {
    fn default() -> Self {
        CameraDef {
            eye: [0.0, 4.0, -8.0],
            target: [0.0, 0.5, 0.0],
            fov: 60.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct LightDef {
    /// Direction the light travels (world space, Y-up).
    pub dir: [f32; 3],
    pub color: [u8; 3],
    pub ambient: f32,
    pub ambient_color: [u8; 3],
    /// The ground's ambient color (a two-color ambient, Bongo-Kart #181):
    /// `ambient_color` is then the sky's. Written bare: `ground_color: (40,
    /// 30, 20)`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub ground_color: Option<[u8; 3]>,
    /// The rim light's strength (0 = off) and color.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rim: f32,
    #[serde(default = "rgb_white", skip_serializing_if = "is_rgb_white")]
    pub rim_color: [u8; 3],
}

fn rgb_white() -> [u8; 3] {
    [255, 255, 255]
}

fn is_rgb_white(c: &[u8; 3]) -> bool {
    *c == [255, 255, 255]
}

impl Default for LightDef {
    fn default() -> Self {
        let d = trino_core::DEFAULT_LIGHT;
        LightDef {
            dir: [d.dir.x, d.dir.y, d.dir.z],
            color: [255, 255, 255],
            ambient: d.ambient,
            ambient_color: [255, 255, 255],
            ground_color: None,
            rim: 0.0,
            rim_color: [255, 255, 255],
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct FogDef {
    pub color: [u8; 3],
    pub near: f32,
    pub far: f32,
}

/// The linear-light tier of a scene ([`trino_core::lit::LinearLight`]).
/// Every field has a default, so `linear_light: Some(())` is a valid start
/// that lights with the scene's `light`; `enabled: false` keeps the tuning
/// while turning it off.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct LinearLightDef {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The sun's strength over `light.color` in linear light (it may pass
    /// 1). Missing: `1 - light.ambient`, what the other tiers give it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub sun: Option<f32>,
    #[serde(default)]
    pub ambient: LinearAmbientDef,
    /// How local lights fade with distance.
    #[serde(default)]
    pub falloff: LocalFalloffDef,
    /// How the spots among them fade toward their outer angle. Not written
    /// while it is the falloff's own.
    #[serde(default, skip_serializing_if = "ConeFadeDef::is_falloff")]
    pub cone: ConeFadeDef,
    /// Multiplies every surface's diffuse color (a dielectric that keeps
    /// 4 % for its reflection: 0.96).
    #[serde(default = "one")]
    pub diffuse: f32,
    /// How much of the sun its shadow takes, 0 to 1.
    #[serde(default = "one")]
    pub shadow_strength: f32,
    /// How strongly surfaces mirror their surroundings
    /// ([`trino_core::lit::Reflection`]). 0, the default, is off and is not
    /// written.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reflection: f32,
    /// What they mirror. Not written while it is the ambient.
    #[serde(default, skip_serializing_if = "LinearSurroundingsDef::is_ambient")]
    pub surroundings: LinearSurroundingsDef,
    /// How far the reflection's rim goes toward the measured law
    /// ([`trino_core::lit::Reflection::grazing`]), 0 to 1. Not written at 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub grazing: f32,
    /// How far a metal's highlights go to the glTF model's
    /// ([`trino_core::lit::LinearLight::metal_shine`]), 0 to 1. Not written
    /// at 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub metal_shine: f32,
}

/// The surroundings a [`LinearLightDef`]'s surfaces mirror.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub enum LinearSurroundingsDef {
    /// The ambient's colors, up, across and down.
    #[default]
    Ambient,
    /// Three colors, from above, from the horizon and from below, times
    /// `intensity`.
    Gradient {
        sky: [u8; 3],
        horizon: [u8; 3],
        ground: [u8; 3],
        #[serde(default = "one")]
        intensity: f32,
    },
}

impl LinearSurroundingsDef {
    fn is_ambient(&self) -> bool {
        *self == LinearSurroundingsDef::Ambient
    }
}

/// Which draws of a scene blend in linear light
/// ([`trino_core::lit::LinearBlend`]). A class left out keeps the encoded
/// blend: `linear_blend: Some((scene: true))` is the 3D alone.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct LinearBlendDef {
    /// The 3D's translucent, additive and water draws, billboards and
    /// particles.
    #[serde(default)]
    pub scene: bool,
    /// The 2D: sprites and rectangles.
    #[serde(default)]
    pub ui: bool,
    /// Text.
    #[serde(default)]
    pub text: bool,
}

/// The ambient of [`LinearLightDef`] ([`trino_core::lit::Ambient`]).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub enum LinearAmbientDef {
    /// `light`'s ambient color, or its sky and ground colors.
    #[default]
    Light,
    /// Three colors, from above, from the horizon and from below, times
    /// `intensity`.
    Trilight {
        sky: [u8; 3],
        equator: [u8; 3],
        ground: [u8; 3],
        #[serde(default = "one")]
        intensity: f32,
    },
    /// Second-order harmonics, linear RGB, in the order of
    /// [`trino_core::lit::AmbientSh::basis`].
    Sh([[f32; 3]; 9]),
}

/// [`trino_core::lit::LocalFalloff`] in files.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LocalFalloffDef {
    /// `(1 - d²/r²)²`, every other tier's.
    #[default]
    Smooth,
    /// `1/d²` windowed to 0 at the radius.
    InverseSquare,
}

/// [`trino_core::lit::ConeFade`] in files.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ConeFadeDef {
    /// `Smooth`'s an S, `InverseSquare`'s the ramp squared.
    #[default]
    Falloff,
    /// An S between the two angles.
    Smooth,
    /// The linear ramp between them, squared.
    Squared,
}

impl ConeFadeDef {
    fn is_falloff(&self) -> bool {
        *self == ConeFadeDef::Falloff
    }
}

impl Default for LinearLightDef {
    fn default() -> Self {
        LinearLightDef {
            enabled: true,
            sun: None,
            ambient: LinearAmbientDef::Light,
            falloff: LocalFalloffDef::Smooth,
            cone: ConeFadeDef::Falloff,
            diffuse: 1.0,
            shadow_strength: 1.0,
            reflection: 0.0,
            surroundings: LinearSurroundingsDef::Ambient,
            grazing: 0.0,
            metal_shine: 0.0,
        }
    }
}

impl LinearLightDef {
    /// The engine settings, enabled or not, over the scene's `light`.
    pub fn core(&self, light: &trino_core::Light) -> trino_core::lit::LinearLight {
        use trino_core::lit::{self, Ambient};
        // A file's negative or non-finite number lights nothing.
        let positive = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
        let rgb = |c: [u8; 3]| lit::linear(trino_core::Color::rgb(c[0], c[1], c[2]));
        let base = lit::LinearLight::from_light(light);
        let mut out = lit::LinearLight {
            sun: match self.sun {
                Some(s) => lit::linear(light.color) * positive(s),
                None => base.sun,
            },
            ambient: match self.ambient {
                LinearAmbientDef::Light => base.ambient,
                LinearAmbientDef::Trilight {
                    sky,
                    equator,
                    ground,
                    intensity,
                } => {
                    let k = positive(intensity);
                    Ambient::Trilight {
                        sky: rgb(sky) * k,
                        equator: rgb(equator) * k,
                        ground: rgb(ground) * k,
                    }
                }
                LinearAmbientDef::Sh(c) => Ambient::Sh(lit::AmbientSh {
                    c: c.map(|v| v3(v.map(|x| if x.is_finite() { x } else { 0.0 }))),
                }),
            },
            falloff: match self.falloff {
                LocalFalloffDef::Smooth => lit::LocalFalloff::Smooth,
                LocalFalloffDef::InverseSquare => lit::LocalFalloff::InverseSquare,
            },
            cone: match self.cone {
                ConeFadeDef::Falloff => lit::ConeFade::Falloff,
                ConeFadeDef::Smooth => lit::ConeFade::Smooth,
                ConeFadeDef::Squared => lit::ConeFade::Squared,
            },
            diffuse: positive(self.diffuse),
            shadow_strength: positive(self.shadow_strength).min(1.0),
            reflection: lit::Reflection::OFF,
            sky_table: lit::SkyId::NONE,
            metal_shine: positive(self.metal_shine).min(1.0),
        };
        let strength = positive(self.reflection);
        if strength > 0.0 {
            out.reflection = match self.surroundings {
                LinearSurroundingsDef::Ambient => lit::Reflection {
                    strength,
                    ..lit::Reflection::from_ambient(&out.ambient)
                },
                LinearSurroundingsDef::Gradient {
                    sky,
                    horizon,
                    ground,
                    intensity,
                } => {
                    let k = positive(intensity);
                    lit::Reflection {
                        sky: rgb(sky) * k,
                        horizon: rgb(horizon) * k,
                        ground: rgb(ground) * k,
                        strength,
                        grazing: 0.0,
                    }
                }
            };
            out.reflection.grazing = positive(self.grazing).min(1.0);
        }
        out
    }
}

/// Ambient occlusion settings of a scene ([`trino_core::AmbientOcclusion`]).
/// Every field has a default, so `ao: ()` is a valid start; `enabled:
/// false` keeps the tuning while turning the pass off.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct AmbientOcclusionDef {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// How far around a point occluders count, meters.
    #[serde(default = "default_ao_radius")]
    pub radius: f32,
    /// Occlusion strength, 0.0 to 2.0.
    #[serde(default = "default_ao_intensity")]
    pub intensity: f32,
    /// Depth bias, meters: keeps surfaces from shadowing themselves.
    #[serde(default = "default_ao_bias")]
    pub bias: f32,
    /// Samples per pixel: `Low` (8), `Medium` (16), `High` (32).
    #[serde(default)]
    pub quality: AoQualityDef,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AoQualityDef {
    Low,
    #[default]
    Medium,
    High,
}

fn default_ao_radius() -> f32 {
    trino_core::AmbientOcclusion::DEFAULT.radius
}
fn default_ao_intensity() -> f32 {
    trino_core::AmbientOcclusion::DEFAULT.intensity
}
fn default_ao_bias() -> f32 {
    trino_core::AmbientOcclusion::DEFAULT.bias
}

impl Default for AmbientOcclusionDef {
    fn default() -> Self {
        AmbientOcclusionDef {
            enabled: true,
            radius: default_ao_radius(),
            intensity: default_ao_intensity(),
            bias: default_ao_bias(),
            quality: AoQualityDef::Medium,
        }
    }
}

impl AmbientOcclusionDef {
    /// The engine settings, enabled or not.
    pub fn core(&self) -> trino_core::AmbientOcclusion {
        trino_core::AmbientOcclusion {
            radius: self.radius,
            intensity: self.intensity,
            bias: self.bias,
            quality: match self.quality {
                AoQualityDef::Low => trino_core::AoQuality::Low,
                AoQualityDef::Medium => trino_core::AoQuality::Medium,
                AoQualityDef::High => trino_core::AoQuality::High,
            },
        }
        .clamped()
    }
}

/// A scene's shadows ([`trino_core::shadow::ShadowSettings`]). Every field
/// has a default, so `shadows: ()` is a valid start; `enabled: false`
/// keeps the tuning while turning them off.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ShadowsDef {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The best tier wanted (`Blob` gives every target the N64's look).
    #[serde(default)]
    pub tier_max: ShadowTierDef,
    /// Shadow map texels per side (a power of two, 256 to 4096); 0 takes
    /// the quality preset's.
    #[serde(default)]
    pub map_size: u16,
    /// How far from the camera shadows reach, meters.
    #[serde(default = "default_shadow_distance")]
    pub distance: f32,
    /// 0 (hard) to 255: the blob's falloff and the map's filter radius.
    #[serde(default = "default_shadow_softness")]
    pub softness: u8,
    /// What a shadowed surface blends toward (RGBA: alpha is the
    /// strength).
    #[serde(default = "default_shadow_color")]
    pub color: [u8; 4],
    /// Contact hardening on the map tier: how much wider the soft edge
    /// grows per meter between caster and receiver (0: an even filter).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub soft_growth: f32,
    /// How far above its receiver a shadow fades out, meters (0: ADR
    /// 0025's, a blob over 4 × its radius + 1 m, the map never).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade_distance: f32,
    /// How far the map tier pulls its casters in along their normals, map
    /// texels (0: not at all; `trino_core::ShadowSettings::normal_bias`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub normal_bias: f32,
    /// Maps the PC's and the Web's distance is split into (ADR 0135): 1
    /// (one map, the default), 2 to 4, or 0 for the quality preset's count.
    /// The preset caps it. In a scene since v18.
    #[serde(
        default = "one_cascade",
        deserialize_with = "cascades_in_range",
        skip_serializing_if = "is_one_cascade"
    )]
    pub cascades: u8,
    /// Where the cascades end, between evenly spaced (0) and logarithmic (1).
    #[serde(
        default = "default_cascade_split",
        deserialize_with = "cascade_split_in_range",
        skip_serializing_if = "is_default_cascade_split"
    )]
    pub cascade_split: f32,
}

fn one_cascade() -> u8 {
    trino_core::shadow::ShadowSettings::DEFAULT.cascades
}
fn is_one_cascade(v: &u8) -> bool {
    *v == one_cascade()
}
fn default_cascade_split() -> f32 {
    trino_core::shadow::ShadowSettings::DEFAULT.cascade_split
}
fn is_default_cascade_split(v: &f32) -> bool {
    *v == default_cascade_split()
}

fn cascades_in_range<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let n = u8::deserialize(d)?;
    if n as usize <= trino_core::shadow_cascades::MAX_CASCADES {
        Ok(n)
    } else {
        Err(serde::de::Error::custom(format!(
            "shadows.cascades is {n}: 1 to 4 maps, or 0 for the quality preset's"
        )))
    }
}

fn cascade_split_in_range<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let x = f32::deserialize(d)?;
    if (0.0..=1.0).contains(&x) {
        Ok(x)
    } else {
        Err(serde::de::Error::custom(format!(
            "shadows.cascade_split is {x}: from 0 (even) to 1 (logarithmic)"
        )))
    }
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// [`trino_core::shadow::ShadowTier`] in files.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ShadowTierDef {
    None,
    Blob,
    Planar,
    #[default]
    Map,
}

impl ShadowTierDef {
    pub const ALL: [ShadowTierDef; 4] = [
        ShadowTierDef::None,
        ShadowTierDef::Blob,
        ShadowTierDef::Planar,
        ShadowTierDef::Map,
    ];

    pub fn core(self) -> trino_core::shadow::ShadowTier {
        use trino_core::shadow::ShadowTier as T;
        match self {
            ShadowTierDef::None => T::None,
            ShadowTierDef::Blob => T::Blob,
            ShadowTierDef::Planar => T::Planar,
            ShadowTierDef::Map => T::Map,
        }
    }
}

fn default_shadow_distance() -> f32 {
    trino_core::shadow::ShadowSettings::DEFAULT.distance
}
fn default_shadow_softness() -> u8 {
    trino_core::shadow::ShadowSettings::DEFAULT.softness
}
fn default_shadow_color() -> [u8; 4] {
    let c = trino_core::shadow::ShadowSettings::DEFAULT.color;
    [c.r, c.g, c.b, c.a]
}

impl Default for ShadowsDef {
    fn default() -> Self {
        ShadowsDef {
            enabled: true,
            tier_max: ShadowTierDef::Map,
            map_size: 0,
            distance: default_shadow_distance(),
            softness: default_shadow_softness(),
            color: default_shadow_color(),
            soft_growth: 0.0,
            fade_distance: 0.0,
            normal_bias: 0.0,
            cascades: one_cascade(),
            cascade_split: default_cascade_split(),
        }
    }
}

impl ShadowsDef {
    /// Whether it says something only a v18 file holds.
    pub fn uses_cascades(&self) -> bool {
        !is_one_cascade(&self.cascades) || !is_default_cascade_split(&self.cascade_split)
    }

    /// The engine settings, enabled or not (clamped to their ranges).
    pub fn core(&self) -> trino_core::shadow::ShadowSettings {
        let [r, g, b, a] = self.color;
        trino_core::shadow::ShadowSettings {
            tier_max: self.tier_max.core(),
            map_size: self.map_size,
            distance: self.distance,
            softness: self.softness,
            color: trino_core::Color::rgba(r, g, b, a),
            soft_growth: self.soft_growth,
            fade_distance: self.fade_distance,
            normal_bias: self.normal_bias,
            cascades: self.cascades,
            cascade_split: self.cascade_split,
        }
        .clamped()
    }
}

/// What an entity's model casts and whether shadows land on it
/// (`trino_core::shadow`, ADR 0025). `shadow: ()` casts the tier's pick
/// with a half-meter blob.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ShadowComponent {
    #[serde(default)]
    pub cast: ShadowCastDef,
    /// The blob's radius, meters (`Blob`, and `Auto` on the blob tier: 0
    /// draws none there, for a character's limbs whose body casts it).
    #[serde(default = "default_blob_radius")]
    pub radius: f32,
    /// Blob and planar shadows land on the top of this entity's box (its
    /// collider, else its model's bounds): a floor, a table, a platform.
    /// The map tier shades every surface regardless.
    #[serde(default, skip_serializing_if = "is_false")]
    pub receive: bool,
    /// Under the linear-light tier the sun's shadow does not darken this
    /// model (`trino_core::DrawFlags::NO_SHADOW_RECEIVE`). The other
    /// tiers ignore it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unshadowed: bool,
}

/// [`trino_core::ShadowCast`] in files.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ShadowCastDef {
    /// Nothing (a receiver that casts nothing).
    None,
    /// A blob on every tier.
    Blob,
    /// The model's shape (projected, or in the map); on the blob tier the
    /// first few of a frame (the N64's two).
    Mesh,
    /// The shape where the tier draws shapes, a blob on the blob tier.
    #[default]
    Auto,
}

impl ShadowCastDef {
    pub const ALL: [ShadowCastDef; 4] = [
        ShadowCastDef::None,
        ShadowCastDef::Blob,
        ShadowCastDef::Mesh,
        ShadowCastDef::Auto,
    ];
}

fn default_blob_radius() -> f32 {
    0.5
}

impl Default for ShadowComponent {
    fn default() -> Self {
        ShadowComponent {
            cast: ShadowCastDef::Auto,
            radius: default_blob_radius(),
            receive: false,
            unshadowed: false,
        }
    }
}

impl ShadowComponent {
    /// What the draw casts ([`trino_core::ModelParams::shadow`]).
    pub fn core(&self) -> trino_core::ShadowCast {
        let radius = if self.radius.is_finite() {
            self.radius.max(0.0)
        } else {
            0.0
        };
        match self.cast {
            ShadowCastDef::None => trino_core::ShadowCast::None,
            ShadowCastDef::Blob => trino_core::ShadowCast::Blob { radius },
            ShadowCastDef::Mesh => trino_core::ShadowCast::Mesh,
            ShadowCastDef::Auto => trino_core::ShadowCast::auto(radius),
        }
    }
}

impl Environment {
    /// What `Renderer::set_ambient_occlusion` takes: `None` without an
    /// `ao` block or with `enabled: false`.
    pub fn core_ao(&self) -> Option<trino_core::AmbientOcclusion> {
        self.ao.filter(|a| a.enabled).map(|a| a.core())
    }

    /// What `Renderer::set_linear_light` takes: `None` without a
    /// `linear_light` block or with `enabled: false`.
    pub fn core_linear_light(&self) -> Option<trino_core::lit::LinearLight> {
        self.linear_light
            .filter(|l| l.enabled)
            .map(|l| l.core(&self.core_light()))
    }

    /// What `Renderer::set_linear_blend` takes: `None` without a
    /// `linear_blend` block or with every class off.
    pub fn core_linear_blend(&self) -> Option<trino_core::lit::LinearBlend> {
        self.linear_blend
            .map(|b| trino_core::lit::LinearBlend {
                scene: b.scene,
                ui: b.ui,
                text: b.text,
            })
            .filter(|b| b.is_on())
    }

    /// What `Renderer::set_shadows` takes: `None` without a `shadows`
    /// block or with `enabled: false`.
    pub fn core_shadows(&self) -> Option<trino_core::shadow::ShadowSettings> {
        self.shadows.filter(|s| s.enabled).map(|s| s.core())
    }

    /// What `Renderer::set_wind` takes: `None` without a `wind` block.
    pub fn core_wind(&self) -> Option<trino_core::wind::Wind> {
        self.wind.map(|w| w.core())
    }

    /// What `Renderer::set_stereo` takes: `None` without a `stereo` block
    /// or with `enabled: false`.
    pub fn core_stereo(&self) -> Option<trino_core::StereoSettings> {
        self.stereo.filter(|s| s.enabled).map(|s| s.core())
    }

    /// What `Renderer::set_post` takes: `None` without a `post` block or
    /// with `enabled: false`.
    pub fn core_post(&self) -> Option<trino_core::PostSettings> {
        self.post.as_ref().filter(|p| p.enabled).map(|p| p.core())
    }

    /// The environment as a console's bake grades it through `lut` (issue
    /// #64, `bake_grading`): the clear, light, ambient and fog colors.
    pub fn graded(&self, lut: &trino_core::Lut<'_>) -> Environment {
        let g = |c: [u8; 3]| {
            let o = lut.apply_color(trino_core::Color::rgb(c[0], c[1], c[2]));
            [o.r, o.g, o.b]
        };
        let mut e = self.clone();
        e.clear = g(e.clear);
        e.light.color = g(e.light.color);
        e.light.ambient_color = g(e.light.ambient_color);
        e.light.ground_color = e.light.ground_color.map(g);
        e.light.rim_color = g(e.light.rim_color);
        if let Some(f) = &mut e.fog {
            f.color = g(f.color);
        }
        e
    }

    pub fn core_camera(&self) -> trino_core::Camera3 {
        let c = &self.camera;
        trino_core::Camera3 {
            eye: v3(c.eye),
            target: v3(c.target),
            fov_y: c.fov.to_radians(),
            ..trino_core::Camera3::DEFAULT
        }
    }

    /// The environment as a cell's is said (`trino_core::CellEnv`).
    pub fn cell_env(&self) -> trino_core::CellEnv {
        let light = self.core_light();
        trino_core::CellEnv {
            ambient: light.ambient,
            ambient_color: light.ambient_color,
            fog: light.fog,
            exposure: 0.0,
        }
    }

    pub fn core_light(&self) -> trino_core::Light {
        let l = &self.light;
        let rgb = |c: [u8; 3]| trino_core::Color::rgb(c[0], c[1], c[2]);
        trino_core::Light {
            dir: v3(l.dir),
            ambient: l.ambient,
            color: rgb(l.color),
            ambient_color: rgb(l.ambient_color),
            fog: match self.fog {
                Some(f) => trino_core::Fog {
                    color: rgb(f.color),
                    near: f.near,
                    far: f.far,
                },
                None => trino_core::Fog::NONE,
            },
            ground: l.ground_color.map(rgb),
            rim: trino_core::Rim {
                color: rgb(l.rim_color),
                strength: l.rim,
            },
        }
    }
}

/// The blob a model's collision mesh bakes to: `models/castle` ->
/// `collision/castle` (`TCOL`, `trino_core::physics::MeshCollider`).
pub fn collision_blob_path(model: &str) -> String {
    format!(
        "collision/{}",
        model.strip_prefix("models/").unwrap_or(model)
    )
}

pub(crate) fn v3(a: [f32; 3]) -> trino_core::Vec3 {
    trino_core::Vec3::new(a[0], a[1], a[2])
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entity {
    pub name: String,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub visible: bool,
    /// Free-form labels game code can query (`spawn`, `enemy`, ...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite: Option<SpriteComponent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelComponent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefab: Option<PrefabInstance>,
    /// Collision shape (solid or trigger) — exported to
    /// `SceneNode::collider` for `trino_core::physics`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collider: Option<ColliderComponent>,
    /// Positional looping sound (waterfalls, machines, torches) — played by
    /// `trino_core::audio::Ambience` near the listener.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundComponent>,
    /// Interior visibility: this entity is a **cell** (a room; everything
    /// under it belongs to it) or a **portal** (a doorway between two
    /// cells) — see `trino_core::vis`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vis: Option<VisComponent>,
    /// What its model casts, whether shadows land on it (ADR 0025; drawn
    /// while `environment.shadows` is on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<ShadowComponent>,
    /// A halo at its position (issue #64): the consoles' bloom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<GlowComponent>,
    /// A point or spot light that follows it (issue #176, ADR 0088).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<LightComponent>,
    /// A particle effect that follows it (issue #339, ADR 0107).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub particles: Option<ParticlesComponent>,
    /// Another camera of the scene, where it is (issue #339, ADR 0107).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraComponent>,
    /// A character's body (issue #66): the controller the game builds
    /// for this spawn point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character: Option<CharacterComponent>,
    /// A high-contrast outline around its model (issue #96): drawn while
    /// the player's high contrast is on, by the scene runtime, the exported
    /// and baked scenes and the editor's simulation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<OutlineComponent>,
    /// Never moves, and is the scenery's to bake (v18, issue #381): written
    /// `static: true`. Inherited; `false` takes a subtree out.
    #[serde(
        rename = "static",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub fixed: Option<bool>,
    /// Whether its draws may be joined with others'. Inherited (v18).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub merge: Option<art::MergeDef>,
    /// What its subtree, a building, is drawn as from far away (v18).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub proxy: Option<art::ProxyDef>,
    /// A material projected on what is behind it (v18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decal: Option<art::DecalDef>,
    /// The paint over its model, a `.tpnt` file without the extension (v18).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::art::paint_path"
    )]
    pub paint: Option<String>,
    /// Masks computed at the bake, under the paint (v18).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_masks: Vec<art::AutoMask>,
    /// The part of a kit it was placed from (v18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kit: Option<art::KitRef>,
    /// A kit's run placed along one of its props (v18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<art::RunDef>,
    /// A seeded turn, offset and scale over its transform (v18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loosen: Option<art::LoosenDef>,
    /// Plants scattered over an area of it (v18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foliage: Option<art::FoliageDef>,
    /// The ground it is (v18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground: Option<String>,
    /// An animation graph that animates its model (issue #65): Play and
    /// the scene player run it with no game code. Not in TSCN or the
    /// exported code yet: a console game drives its graph itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_graph: Option<AnimGraphComponent>,
    /// Typed game data (issue #174, ADR 0053): a `kind` and fields the game
    /// reads at run time (`BakedScene::props`), with references to other
    /// entities resolved to node indices at bake time. Data only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub props: Option<PropsComponent>,
    /// The blocks of an entity that has several (issue #325, ADR 0097), in
    /// order, after `props` in a file with both. Read them all with
    /// [`Entity::blocks`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<PropsComponent>,
    /// What changes on PC, N64 and 3DS (model, material, scale,
    /// visibility, or not there at all) — see [`platform`].
    #[serde(default, skip_serializing_if = "PlatformVariants::is_empty")]
    pub platforms: PlatformVariants,
    /// Of a root of a level held by its files ([`level::Level`]): 0 is in the
    /// level's own, `i` in its part `i - 1`. In no file, and 0 everywhere else.
    #[serde(skip)]
    pub part: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Entity>,
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

impl Entity {
    pub fn new(name: impl Into<String>) -> Self {
        Entity {
            name: name.into(),
            transform: Transform::default(),
            visible: true,
            tags: Vec::new(),
            sprite: None,
            model: None,
            prefab: None,
            collider: None,
            sound: None,
            vis: None,
            shadow: None,
            glow: None,
            light: None,
            particles: None,
            camera: None,
            character: None,
            outline: None,
            fixed: None,
            merge: None,
            proxy: None,
            decal: None,
            paint: None,
            auto_masks: Vec::new(),
            kit: None,
            run: None,
            loosen: None,
            foliage: None,
            ground: None,
            anim_graph: None,
            props: None,
            blocks: Vec::new(),
            platforms: PlatformVariants::default(),
            part: 0,
            children: Vec::new(),
        }
    }

    /// Its blocks of props in order, one or several.
    pub fn blocks(&self) -> impl Iterator<Item = &PropsComponent> + Clone {
        self.props.iter().chain(&self.blocks)
    }

    /// [`blocks`](Self::blocks), to change them.
    pub fn blocks_mut(&mut self) -> impl Iterator<Item = &mut PropsComponent> {
        self.props.iter_mut().chain(&mut self.blocks)
    }

    /// These blocks and no others, as the file writes them: one is `props`,
    /// several are `blocks`.
    pub fn set_blocks(&mut self, mut blocks: Vec<PropsComponent>) {
        self.props = if blocks.len() == 1 {
            blocks.pop()
        } else {
            None
        };
        self.blocks = blocks;
    }

    /// The `nth` block (from 0) of `kind`.
    pub fn block(&self, kind: &str, nth: usize) -> Option<&PropsComponent> {
        self.blocks().filter(|p| p.kind == kind).nth(nth)
    }

    /// Builder: a model entity.
    pub fn with_model(mut self, model: ModelComponent) -> Self {
        self.model = Some(model);
        self
    }

    pub fn at(mut self, pos: [f32; 3]) -> Self {
        self.transform.pos = pos;
        self
    }
}

/// Local transform relative to the parent. 3D world is Y-up (meters);
/// sprites read `pos.x/pos.y` as screen pixels (Y-down) and `rot.z`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub struct Transform {
    pub pos: [f32; 3],
    /// Euler XYZ, **degrees** (human- and AI-friendly).
    pub rot: [f32; 3],
    /// The exact rotation, `(x, y, z, w)` (issue #327, ADR 0096). When it is
    /// there it **is** the rotation, kept bit for bit, and `rot` is what
    /// people read; [`set_rot`](Self::set_rot) changes both. (A 2D sprite
    /// turns by `rot.z`.)
    #[serde(
        default,
        deserialize_with = "anim::bare",
        serialize_with = "anim::bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub quat: Option<[f32; 4]>,
    pub scale: [f32; 3],
}

impl PartialEq for Transform {
    fn eq(&self, other: &Self) -> bool {
        tally::compare();
        let Transform {
            pos,
            rot,
            quat,
            scale,
        } = self;
        (pos, rot, quat, scale) == (&other.pos, &other.rot, &other.quat, &other.scale)
    }
}

impl Default for Transform {
    fn default() -> Self {
        Transform {
            pos: [0.0; 3],
            rot: [0.0; 3],
            quat: None,
            scale: [1.0; 3],
        }
    }
}

/// More than this between `rot` and `quat` is two rotations, not the
/// rounding of one, degrees.
pub const ROTATION_TOLERANCE_DEG: f32 = 0.1;

impl Transform {
    /// Turn it to the Euler angles `rot` (degrees). A transform with an exact
    /// rotation gets the one of the new angles
    /// ([`trino_core::Quat::from_euler_degrees`]); one without stays without.
    /// The angles it already has change nothing, so putting an edit back
    /// where it started keeps the bits.
    pub fn set_rot(&mut self, rot: [f32; 3]) {
        if rot.map(f32::to_bits) == self.rot.map(f32::to_bits) {
            return;
        }
        self.rot = rot;
        if self.quat.is_some() {
            let q = trino_core::Quat::from_euler_degrees(rot);
            self.quat = Some([q.x, q.y, q.z, q.w]);
        }
    }

    /// `quat` scaled to length 1; `None` without one, or when it is no
    /// rotation (zero, or not finite).
    pub fn exact_rotation(&self) -> Option<trino_core::Quat> {
        let q = self.quat?;
        // In 64 bits: no `f32` overflows or vanishes when squared.
        let len = q.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>().sqrt();
        if !len.is_finite() || len == 0.0 {
            return None;
        }
        let [x, y, z, w] = q.map(|v| (f64::from(v) / len) as f32);
        Some(trino_core::Quat::new(x, y, z, w))
    }

    /// Its rotation as a unit quaternion: the exact one, else the angles'.
    /// Scaling to length 1 may change the last bit of an exact one: the bits
    /// the file has are in `quat`.
    pub fn rotation(&self) -> trino_core::Quat {
        self.exact_rotation()
            .unwrap_or_else(|| trino_core::Quat::from_euler_degrees(self.rot))
    }

    /// How far `rot` is from the exact rotation, degrees; `None` without one.
    pub fn rotation_gap(&self) -> Option<f32> {
        let q = self.exact_rotation()?;
        let angles = trino_core::Quat::from_euler_degrees(self.rot);
        Some(q.angle(angles).to_degrees())
    }

    /// `quat` is written and is no rotation: `rot` is used.
    pub fn quat_problem(&self) -> Option<&'static str> {
        (self.quat.is_some() && self.exact_rotation().is_none())
            .then_some("its `quat` is not a rotation (zero, or not finite): `rot` is used")
    }

    /// The angles to go on turning from, degrees: `rot`, or the exact
    /// rotation's own when `rot` is another one's, so that a turn starts
    /// where the entity is drawn.
    pub fn angles(&self) -> [f32; 3] {
        match (self.rotation_mismatch(), self.exact_rotation()) {
            (Some(_), Some(q)) => {
                let e = q.to_euler(trino_core::EulerOrder::Xyz);
                [e.x, e.y, e.z].map(f32::to_degrees)
            }
            _ => self.rot,
        }
    }

    /// `rot` and `quat` are two rotations, in words.
    pub fn rotation_mismatch(&self) -> Option<String> {
        let gap = self
            .rotation_gap()
            .filter(|g| g.is_nan() || *g > ROTATION_TOLERANCE_DEG)?;
        Some(format!(
            "`rot` and `quat` are {gap:.2} degrees apart: `quat` is the rotation (turn it in \
             the editor, or delete `quat`, to go by the angles)"
        ))
    }

    /// Local to parent. With an exact rotation there is no trigonometry in
    /// it.
    pub fn matrix(&self) -> trino_core::Mat34 {
        if let Some(q) = self.exact_rotation() {
            return trino_core::Mat34::from_trs(v3(self.pos), q, v3(self.scale));
        }
        trino_core::Mat34::from_rotation_scale_translation(
            trino_core::Vec3::new(
                self.rot[0].to_radians(),
                self.rot[1].to_radians(),
                self.rot[2].to_radians(),
            ),
            v3(self.scale),
            v3(self.pos),
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SpriteComponent {
    /// Logical asset path, e.g. `"sprites/player"`.
    pub path: String,
    #[serde(default)]
    pub flip_x: bool,
    #[serde(default)]
    pub flip_y: bool,
    #[serde(default = "white")]
    pub tint: [u8; 4],
}

pub(crate) fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

pub(crate) fn white() -> [u8; 4] {
    [255, 255, 255, 255]
}

impl SpriteComponent {
    pub fn new(path: impl Into<String>) -> Self {
        SpriteComponent {
            path: path.into(),
            flip_x: false,
            flip_y: false,
            tint: white(),
        }
    }

    pub fn sprite_id(&self) -> SpriteId {
        SpriteId(trino_core::asset_id(&self.path))
    }
}

/// Draws a baked model (`models/<name>` — glTF or a placeholder primitive).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct ModelComponent {
    /// Logical asset path, e.g. `"models/crate"`.
    pub path: String,
    /// Material file, e.g. `"materials/wood"`. None = default surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// Per-entity tint multiplied over the material's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<[u8; 4]>,
    /// Animation clip to play (models with a baked skeleton).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim: Option<AnimComponent>,
    /// Distance levels: from `distance` on, draw `path` (a cheaper model —
    /// fake objects make good far levels), an `impostor` (a pre-rendered
    /// billboard, 2 triangles) or nothing. Sorted by distance on resolve;
    /// each level can move or drop out per platform.
    /// `Auto` or `Auto(..)` (v18) asks the engine to make them.
    #[serde(default, skip_serializing_if = "art::LodChain::is_default")]
    pub lod: art::LodChain,
    /// Colors of the model's color slots (issue #96): a semantic color of
    /// `assets/palettes.ron`, which follows the player's color-vision mode,
    /// or a literal color. Slots left out keep their baked color.
    ///
    /// ```ron
    /// palette: [(slot: 1, color: Semantic("team.home")), (slot: 2, color: Rgb((20, 20, 30)))]
    /// ```
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette: Vec<SlotColorDef>,
    /// The colors of this entity's tint groups, by name, where its material
    /// names a surface palette (issue #367): ten houses of one model in ten
    /// colors, drawn in one instanced call.
    /// `palette_tint: [(tint: "walls", color: "#d9c27a")]`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette_tint: Vec<PaletteTintDef>,
    /// One material per submesh of a model baked with several (issue #177,
    /// ADR 0059; the manifest's `submeshes = true`): entry `i` is a material
    /// file (`"materials/wood"`) for submesh `i`, in the order `cargo xtask
    /// model inspect` lists them; `""` keeps `material` (or the default
    /// surface) for that one. Give one entry per submesh: a submesh with
    /// none is not drawn. The entity's `tint` multiplies each. Empty (the
    /// usual) draws the model whole with `material`, as before. A material's
    /// water is ignored here (a water surface is a whole model's). Platform
    /// variants swap `model` and `material`, never this list.
    ///
    /// ```ron
    /// materials: ["materials/wall", "materials/roof"]
    /// ```
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<String>,
}

/// One color slot of a [`ModelComponent`] (issue #96).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SlotColorDef {
    /// The mesh's color slot, 1..=4 (glTF `_SLOT`).
    pub slot: u8,
    pub color: SlotColor,
}

/// A slot's color: a name of `assets/palettes.ron` or a literal.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum SlotColor {
    Semantic(String),
    Rgb([u8; 3]),
}

/// The high-contrast outline of an entity's model (issue #96,
/// `trino_core::access::Outline`): `outline: Some(())` is a 2-pixel ring
/// in the engine's yellow around the model's bounding sphere.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OutlineComponent {
    #[serde(default = "outline_color")]
    pub color: [u8; 3],
    /// The sphere's radius in the entity's space; 0 = from the model's
    /// bounds (the usual).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub radius: f32,
    /// The ring's width in a 240-line picture's pixels.
    #[serde(default = "outline_pixels")]
    pub pixels: f32,
}

fn outline_color() -> [u8; 3] {
    let c = trino_core::access::OUTLINE_COLOR;
    [c.r, c.g, c.b]
}

fn outline_pixels() -> f32 {
    2.0
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

impl Default for OutlineComponent {
    fn default() -> Self {
        OutlineComponent {
            color: outline_color(),
            radius: 0.0,
            pixels: outline_pixels(),
        }
    }
}

impl SlotColorDef {
    /// `slot` (1..=4) as an index into a `Palette`.
    pub fn index(&self) -> Option<usize> {
        (1..=4).contains(&self.slot).then(|| self.slot as usize - 1)
    }
}

/// One LOD level of a [`ModelComponent`]: a chain full mesh → light mesh →
/// impostor → nothing, with distances per platform.
///
/// ```ron
/// lod: [
///     (distance: 12.0, path: Some("models/tree-light")),
///     (distance: 30.0, impostor: Some("impostors/tree"), platforms: (n64: Some(Never))),
///     (distance: 60.0, platforms: (n64: Some(At(35.0)))),
/// ]
/// ```
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct LodDef {
    /// Camera distance (world units) where this level starts.
    pub distance: f32,
    /// Model logical path (`models/tree-far`); `None` (and no impostor) =
    /// culled.
    #[serde(default)]
    pub path: Option<String>,
    /// An impostor (`impostors/<name>`, baked by `cargo xtask impostor
    /// bake`) drawn instead of a mesh. Wins over `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impostor: Option<String>,
    /// Where this level starts on each platform, when not at `distance`
    /// (`At(d)`), or that it is skipped there (`Never`).
    #[serde(default, skip_serializing_if = "LodPlatforms::is_empty")]
    pub platforms: LodPlatforms,
}

impl LodDef {
    /// The level's start distance on `target` (`None` = not used there).
    pub fn distance_on(&self, target: Target) -> Option<f32> {
        match self.platforms.get(target) {
            Some(LodAt::At(d)) => Some(*d),
            Some(LodAt::Never) => None,
            None => Some(self.distance),
        }
    }
}

/// A LOD level's distance on one platform.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum LodAt {
    /// Starts at this distance there.
    At(f32),
    /// Not used there (the previous level keeps drawing).
    Never,
}

/// Per-platform [`LodAt`]s of a level (`None` = the level's `distance`;
/// the Web takes the PC's when it has none, a hardware tier its console's,
/// like [`PlatformVariants::get`]).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct LodPlatforms {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<LodAt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n64: Option<LodAt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n3ds: Option<LodAt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<LodAt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n64_expanded: Option<LodAt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n3ds_new: Option<LodAt>,
}

impl LodPlatforms {
    pub fn is_empty(&self) -> bool {
        Target::EVERY.iter().all(|t| self.own(*t).is_none())
    }

    /// The start `target` uses: its own, else its fallback's.
    pub fn get(&self, target: Target) -> Option<&LodAt> {
        self.own(target)
            .or_else(|| target.fallback().and_then(|f| self.own(f)))
    }

    /// The start written for `target` itself (no fallback).
    pub fn own(&self, target: Target) -> Option<&LodAt> {
        match target {
            Target::Pc => self.pc.as_ref(),
            Target::N64 => self.n64.as_ref(),
            Target::N3ds => self.n3ds.as_ref(),
            Target::Web => self.web.as_ref(),
            Target::N64Expanded => self.n64_expanded.as_ref(),
            Target::N3dsNew => self.n3ds_new.as_ref(),
        }
    }

    pub fn get_mut(&mut self, target: Target) -> &mut Option<LodAt> {
        match target {
            Target::Pc => &mut self.pc,
            Target::N64 => &mut self.n64,
            Target::N3ds => &mut self.n3ds,
            Target::Web => &mut self.web,
            Target::N64Expanded => &mut self.n64_expanded,
            Target::N3dsNew => &mut self.n3ds_new,
        }
    }
}

impl ModelComponent {
    pub fn new(path: impl Into<String>) -> Self {
        ModelComponent {
            path: path.into(),
            material: None,
            tint: None,
            anim: None,
            lod: art::LodChain::default(),
            palette: Vec::new(),
            palette_tint: Vec::new(),
            materials: Vec::new(),
        }
    }

    pub fn model_id(&self) -> trino_core::ModelId {
        trino_core::ModelId(trino_core::asset_id(&self.path))
    }
}

/// Collision shape of an entity, local to its transform (the transform
/// scales/rotates it; collision uses the resulting world box — see
/// `trino_core::physics`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ColliderComponent {
    #[serde(default)]
    pub shape: ShapeDef,
    /// Center offset from the entity origin (local units).
    #[serde(default, skip_serializing_if = "is_zero3")]
    pub offset: [f32; 3],
    /// Overlap-only (coins, doors, kill zones) instead of solid.
    #[serde(default, skip_serializing_if = "is_false")]
    pub trigger: bool,
    /// Its layer, by name (`assets/physics.ron`); the default layer when
    /// omitted.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub layer: Option<String>,
    /// A platform bodies jump up through and land on (boxes; issue #66).
    #[serde(default, skip_serializing_if = "is_false")]
    pub one_way: bool,
}

impl Default for ColliderComponent {
    fn default() -> Self {
        ColliderComponent {
            shape: ShapeDef::Auto,
            offset: [0.0; 3],
            trigger: false,
            layer: None,
            one_way: false,
        }
    }
}

/// A character's body (issue #66): a player or NPC spawn the game builds a
/// `trino_core::physics::CharacterController` for.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CharacterComponent {
    #[serde(default = "char_height")]
    pub height: f32,
    #[serde(default = "char_radius")]
    pub radius: f32,
    #[serde(default = "char_slope")]
    pub max_slope_deg: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub step_height: f32,
}

fn char_height() -> f32 {
    trino_core::physics::Character::DEFAULT.height
}

fn char_radius() -> f32 {
    trino_core::physics::Character::DEFAULT.radius
}

fn char_slope() -> f32 {
    trino_core::physics::Character::DEFAULT.max_slope_deg
}

impl Default for CharacterComponent {
    fn default() -> Self {
        CharacterComponent {
            height: char_height(),
            radius: char_radius(),
            max_slope_deg: char_slope(),
            step_height: 0.0,
        }
    }
}

impl CharacterComponent {
    pub fn to_core(&self) -> trino_core::physics::Character {
        trino_core::physics::Character {
            radius: self.radius,
            height: self.height,
            max_slope_deg: self.max_slope_deg,
            step_height: self.step_height,
        }
    }
}

/// The side a ramp's top rises toward (local axes).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RampDirDef {
    #[default]
    PosX,
    NegX,
    PosZ,
    NegZ,
}

impl RampDirDef {
    pub fn to_core(self) -> trino_core::physics::RampDir {
        use trino_core::physics::RampDir;
        match self {
            RampDirDef::PosX => RampDir::PosX,
            RampDirDef::NegX => RampDir::NegX,
            RampDirDef::PosZ => RampDir::PosZ,
            RampDirDef::NegZ => RampDir::NegZ,
        }
    }

    pub const ALL: [RampDirDef; 4] = [
        RampDirDef::PosX,
        RampDirDef::NegX,
        RampDirDef::PosZ,
        RampDirDef::NegZ,
    ];
}

fn is_zero3(v: &[f32; 3]) -> bool {
    *v == [0.0; 3]
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Interior visibility volume. Sizes are **full** box sizes in local
/// units, centered on the entity origin (rotation/scale give the world box
/// that encloses the result).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum VisComponent {
    /// A room. Its descendants are drawn only while it is visible.
    /// `groups` (v6): the asset groups its contents come from, streamed in
    /// while it is in view (`trino_core::vis::CellGroups`).
    Cell {
        size: [f32; 3],
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        groups: Vec<String>,
        /// The cell of every point no other cell holds, one per scene
        /// (scene v18, issue #377). What is in no cell belongs to it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        exterior: bool,
        /// What the room changes of the scene's environment (v18).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        environment: Option<CellEnvDef>,
    },
    /// A doorway joining the cells named `a` and `b` (entity names or
    /// name paths, like `house/kitchen`). Make it cover the opening.
    Portal {
        size: [f32; 3],
        a: String,
        b: String,
        /// `false`: a door that starts shut (v18, issue #377). Nothing is
        /// seen or reached through a shut portal.
        #[serde(default = "yes", skip_serializing_if = "is_yes")]
        open: bool,
        /// How near the eye loads the room behind the shut door, metres.
        #[serde(
            default = "default_preload",
            skip_serializing_if = "is_default_preload"
        )]
        preload: f32,
        /// How long an opening door waits for the rooms, seconds.
        #[serde(default = "default_limit", skip_serializing_if = "is_default_limit")]
        limit: f32,
        /// The entity's model covers the doorway while the door waited past
        /// its limit: the game draws it, not the scene.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stand_in: bool,
    },
}

/// What a cell changes of the scene's environment while the camera is in it
/// (`trino_core::CellEnv`). A value left out is the scene's; `fog` left out
/// is no fog in the room.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CellEnvDef {
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub ambient: Option<f32>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub ambient_color: Option<[u8; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fog: Option<FogDef>,
    /// Stops over the scene's exposure (PC and Web).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub exposure: Option<f32>,
}

impl CellEnvDef {
    /// The room's environment over the scene's.
    pub fn over(&self, scene: &trino_core::CellEnv) -> trino_core::CellEnv {
        let rgb = |c: [u8; 3]| trino_core::Color::rgb(c[0], c[1], c[2]);
        trino_core::CellEnv {
            ambient: self.ambient.unwrap_or(scene.ambient),
            ambient_color: self.ambient_color.map_or(scene.ambient_color, rgb),
            fog: self.fog.map_or(trino_core::Fog::NONE, |f| trino_core::Fog {
                color: rgb(f.color),
                near: f.near,
                far: f.far,
            }),
            exposure: self.exposure.unwrap_or(0.0),
        }
    }
}

/// [`VisComponent::Portal`]'s `preload` when it is not written.
pub const PORTAL_PRELOAD: f32 = 8.0;
/// [`VisComponent::Portal`]'s `limit` when it is not written.
pub const PORTAL_LIMIT: f32 = 2.0;

fn default_preload() -> f32 {
    PORTAL_PRELOAD
}

fn default_limit() -> f32 {
    PORTAL_LIMIT
}

fn is_default_preload(v: &f32) -> bool {
    *v == PORTAL_PRELOAD
}

fn is_default_limit(v: &f32) -> bool {
    *v == PORTAL_LIMIT
}

fn is_yes(v: &bool) -> bool {
    *v
}

impl VisComponent {
    /// A room that says only its size.
    pub fn cell(size: [f32; 3]) -> VisComponent {
        VisComponent::Cell {
            size,
            groups: Vec::new(),
            exterior: false,
            environment: None,
        }
    }

    /// An open doorway between the cells `a` and `b`.
    pub fn portal(size: [f32; 3], a: impl Into<String>, b: impl Into<String>) -> VisComponent {
        VisComponent::Portal {
            size,
            a: a.into(),
            b: b.into(),
            open: true,
            preload: PORTAL_PRELOAD,
            limit: PORTAL_LIMIT,
            stand_in: false,
        }
    }

    /// Does it use a field scene v18 added?
    pub(crate) fn is_v18(&self) -> bool {
        match self {
            VisComponent::Cell {
                exterior,
                environment,
                ..
            } => *exterior || environment.is_some(),
            VisComponent::Portal {
                open,
                preload,
                limit,
                stand_in,
                ..
            } => !*open || !is_default_preload(preload) || !is_default_limit(limit) || *stand_in,
        }
    }
}

/// A positional sound source (a looping sound effect; on the N64 declare
/// it with `loop = true` in the manifest).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SoundComponent {
    /// Logical path, e.g. `"sounds/water"`.
    pub path: String,
    /// Heard within this distance (world units), fading to silence.
    #[serde(default = "default_sound_radius")]
    pub radius: f32,
    #[serde(default = "one")]
    pub volume: f32,
}

fn default_sound_radius() -> f32 {
    10.0
}

impl SoundComponent {
    pub fn new(path: impl Into<String>) -> Self {
        SoundComponent {
            path: path.into(),
            radius: default_sound_radius(),
            volume: 1.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub enum ShapeDef {
    /// The bounding box of the entity's model (fake objects collide as
    /// their shape's box) — resolved from [`Library::model_bounds`].
    #[default]
    Auto,
    /// Full size (not half extents), local units.
    Box {
        size: [f32; 3],
    },
    Sphere {
        radius: f32,
    },
    /// Y-aligned; `height` includes the caps.
    Capsule {
        radius: f32,
        height: f32,
    },
    /// A box (full size) whose top slopes up toward `dir` (issue #66).
    Ramp {
        size: [f32; 3],
        #[serde(default)]
        dir: RampDirDef,
    },
    /// A triangle mesh: the collision of the manifest model at this path
    /// (`Mesh("models/castle")`; its `collision` key, else its visual
    /// mesh), baked to the `collision/<name>` blob.
    Mesh(String),
}

/// The graph an entity plays (`anim_graph: Some((graph: "anim/strider",
/// state: "locomotion", params: {"speed": 0.8}))`): its start state (the
/// graph's when omitted) and parameter values set once at the start.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AnimGraphComponent {
    /// The graph's blob path (`anim/<name>`, from `assets/anim/<name>.anim.ron`).
    pub graph: String,
    #[serde(
        default,
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub params: std::collections::BTreeMap<String, f32>,
    /// Move the entity by the graph's root motion (default: yes).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub root_motion: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AnimComponent {
    pub clip: String,
    #[serde(default = "one")]
    pub speed: f32,
}

fn one() -> f32 {
    1.0
}

fn boot_only() -> Vec<String> {
    vec!["boot".to_string()]
}

impl Scene {
    pub fn new(name: impl Into<String>) -> Self {
        Scene {
            version: SCENE_VERSION,
            name: name.into(),
            requires: boot_only(),
            parts: Vec::new(),
            environment: Environment::default(),
            entities: Vec::new(),
        }
    }

    /// Parse + migrate. The single entry point for reading scenes.
    pub fn from_ron(text: &str) -> Result<Scene, String> {
        // Peek the version before full parsing so old schemas route to
        // their migration.
        let version = version_of(text).map_err(|e| format!("scene parse error: {e}"))?;
        match version {
            SCENE_VERSION => ron::from_str(text)
                .map_err(|e| format!("scene parse error: {}", art::at_the_lods_line(e))),
            // v17 is v18 without the fields of issue #381 (the shadows'
            // cascades of #379 among them),
            // v16 is v17 without `parts` (issue #337), v15 is v16 without
            // what issue #334 adds to an override, v14 is v15
            // without the components of issue #339,
            // v13 is v14 without the types of issue #326, v12 is v13 without
            // `blocks` (issue #325), v11 is v12 without exact
            // rotations (issue #327), v10 is v11 without the newer instance overrides (issue #175), v9
            // is v10 without lights (issue #176), v8 is v9 without `props` (issue #174), v7 is v8 without
            // semantic slot colors and outlines (issue
            // #96), v6 is v7 without shadows, v5 is v6 without groups (`requires`
            // defaults to boot), v4 is v5 without the hardware tiers, v3 is
            // v4 without the Web, v2 is v3 without variants: same fields,
            // defaults fill the rest.
            2..=17 => {
                let mut scene: Scene = ron::from_str(text).map_err(|e| {
                    let e = art::at_the_lods_line(e);
                    format!("scene parse error (v{} file): {e}", version)
                })?;
                scene.version = SCENE_VERSION;
                Ok(scene)
            }
            1 => {
                let v1: v1::Scene =
                    ron::from_str(text).map_err(|e| format!("scene (v1) parse error: {e}"))?;
                Ok(v1.migrate())
            }
            older if older < SCENE_VERSION => Err(format!(
                "scene version {older} has no migration path (current {SCENE_VERSION}) — \
                 this is a bug: migrations must exist for every released version"
            )),
            newer => Err(format!(
                "scene version {newer} is newer than this engine understands \
                 ({SCENE_VERSION}) — update Trino"
            )),
        }
    }

    /// The version its file is written with: the lowest that holds it.
    pub fn file_version(&self) -> u32 {
        let uses = |f: fn(&Entity) -> bool| self.entities.iter().any(f);
        let shadows = self.environment.shadows.as_ref();
        if uses(art::uses) || shadows.is_some_and(ShadowsDef::uses_cascades) {
            18
        } else if !self.parts.is_empty() {
            17
        } else if uses(uses_parts) {
            16
        } else if uses(carried::uses) {
            15
        } else if uses(uses_types) {
            14
        } else if uses(uses_blocks) {
            13
        } else if uses(uses_quat) {
            12
        } else {
            SCENE_BASE_VERSION
        }
    }

    /// The scene's file. Of a level, its own file: the parts' entities are in
    /// theirs ([`level::part_scene`]).
    pub fn to_ron(&self) -> String {
        let own = self.own();
        with_version(to_ron_pretty(&*own), own.file_version())
    }

    /// What this scene's own file has.
    pub(crate) fn own(&self) -> std::borrow::Cow<'_, Scene> {
        if !self.entities.iter().any(level::marked) {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut own = Scene {
            entities: Vec::new(),
            requires: self.requires.clone(),
            parts: self.parts.clone(),
            environment: self.environment.clone(),
            name: self.name.clone(),
            version: self.version,
        };
        own.entities = level::roots(self, 0);
        std::borrow::Cow::Owned(own)
    }

    /// The scene as text, changing in `disk` (its file's text) only what
    /// differs: comments and layout stay, and an edited field is one line of
    /// a diff. A file from before this version gets its number changed too.
    /// [`to_ron`](Self::to_ron) when `disk` is not a scene (or a v1 one), or
    /// it doesn't come out as this scene. [`lost_comments`] says what the
    /// result left behind.
    pub fn to_ron_over(&self, disk: &str) -> String {
        // (v1 has other fields: nothing of its text can stay.)
        let versions = 2..=SCENE_VERSION;
        rewrite(disk, versions, &*self.own(), Scene::from_ron, Scene::to_ron)
    }

    /// Every asset the scene names, by logical path (`models/boar`,
    /// `sprites/hud`, `sounds/water`), each once, sorted: its entities'
    /// sprites, models (with their LOD levels and platform variants),
    /// sounds and particle effects, and the assets its `props` name. Prefab instances' assets
    /// live in the prefab files.
    pub fn asset_refs(&self) -> Vec<String> {
        fn walk(e: &Entity, out: &mut Vec<String>) {
            tally::visit();
            if let Some(s) = &e.sprite {
                out.push(s.path.clone());
            }
            if let Some(m) = &e.model {
                out.push(m.path.clone());
                out.extend(m.lod.iter().filter_map(|l| l.path.clone()));
            }
            if let Some(s) = &e.sound {
                out.push(s.path.clone());
            }
            if let Some(p) = &e.particles {
                out.push(p.effect.clone());
            }
            for p in e.blocks() {
                for f in &p.fields {
                    out.extend(f.value.assets().into_iter().map(String::from));
                }
            }
            out.extend(e.platforms.models().map(String::from));
            for o in e.prefab.iter().flat_map(|i| &i.overrides) {
                if let Some(Swap::Replace(m)) = &o.model {
                    out.push(m.path.clone());
                    out.extend(m.lod.iter().filter_map(|l| l.path.clone()));
                }
                o.added.iter().for_each(|a| walk(a, out));
            }
            for c in &e.children {
                walk(c, out);
            }
        }
        let mut out = Vec::new();
        for e in &self.entities {
            walk(e, &mut out);
        }
        out.sort();
        out.dedup();
        out
    }

    /// The groups of the scene's cells, by name path, in cell order.
    pub fn cell_groups(&self) -> Vec<(String, Vec<String>)> {
        fn walk<'a>(e: &'a Entity, path: &mut Vec<&'a str>, out: &mut Vec<(String, Vec<String>)>) {
            tally::visit();
            path.push(&e.name);
            if let Some(VisComponent::Cell { groups, .. }) = &e.vis
                && !groups.is_empty()
            {
                let name = path
                    .iter()
                    .fold(String::new(), |above, name| match above.is_empty() {
                        true => name.to_string(),
                        false => format!("{above}/{name}"),
                    });
                out.push((name, groups.clone()));
            }
            for c in &e.children {
                walk(c, path, out);
            }
            path.pop();
        }
        let (mut path, mut out) = (Vec::new(), Vec::new());
        for e in &self.entities {
            walk(e, &mut path, &mut out);
        }
        out
    }

    /// The scene at `path`, with every part of a level in it, as if it were
    /// one file.
    pub fn load(path: &std::path::Path) -> Result<Scene, String> {
        Ok(level::Level::load(path)?.flat())
    }

    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        write_text(path, &self.to_ron())
    }

    /// Entity at an index path (`[2, 0]` = first child of the third root).
    pub fn get(&self, path: &[usize]) -> Option<&Entity> {
        let (first, rest) = path.split_first()?;
        let mut e = self.entities.get(*first)?;
        for &i in rest {
            e = e.children.get(i)?;
        }
        Some(e)
    }

    /// The name the resolved draws give the entity at `path`: its
    /// ancestors' names and its own joined by `/` (`lamp-1/lamp/bulb`), as
    /// in [`crate::DrawItem::name`] and the budget's entity lists.
    pub fn draw_name(&self, path: &[usize]) -> Option<String> {
        let (first, rest) = path.split_first()?;
        let mut e = self.entities.get(*first)?;
        let mut name = e.name.clone();
        for &i in rest {
            e = e.children.get(i)?;
            name.push('/');
            name.push_str(&e.name);
        }
        Some(name)
    }

    /// The index path of the entity whose draws are named `name`
    /// ([`Scene::draw_name`]).
    pub fn find_draw_name(&self, name: &str) -> Option<Vec<usize>> {
        let mut found = None;
        self.walk(|p, _| {
            if found.is_none() && self.draw_name(p).as_deref() == Some(name) {
                found = Some(p.to_vec());
            }
        });
        found
    }

    pub fn get_mut(&mut self, path: &[usize]) -> Option<&mut Entity> {
        let (first, rest) = path.split_first()?;
        let mut e = self.entities.get_mut(*first)?;
        for &i in rest {
            e = e.children.get_mut(i)?;
        }
        Some(e)
    }

    /// Sibling list that contains `path` (roots or a parent's children).
    pub fn siblings_mut(&mut self, path: &[usize]) -> Option<&mut Vec<Entity>> {
        match path.split_last()? {
            (_, []) => Some(&mut self.entities),
            (_, parent) => self.get_mut(parent).map(|p| &mut p.children),
        }
    }

    /// Remove and return the entity at `path`.
    pub fn remove(&mut self, path: &[usize]) -> Option<Entity> {
        let &last = path.last()?;
        let list = self.siblings_mut(path)?;
        (last < list.len()).then(|| list.remove(last))
    }

    /// Insert `entity` as the last child of `parent` (`None` = root, of the
    /// file [`Entity::part`] says). Returns the new entity's path.
    pub fn insert(&mut self, parent: Option<&[usize]>, mut entity: Entity) -> Option<Vec<usize>> {
        match parent {
            None => {
                self.entities.push(entity);
                Some(vec![self.entities.len() - 1])
            }
            Some(p) => {
                // (It is in its root's file.)
                level::clear(&mut entity);
                let parent = self.get_mut(p)?;
                parent.children.push(entity);
                let mut path = p.to_vec();
                path.push(parent.children.len() - 1);
                Some(path)
            }
        }
    }

    /// Move the entity at `from` under `new_parent` (`None` = root),
    /// refusing to move an entity into its own subtree. A child that becomes a
    /// root stays in the file it was in. Returns the new path.
    pub fn reparent(&mut self, from: &[usize], new_parent: Option<&[usize]>) -> Option<Vec<usize>> {
        self.move_to(&[from.to_vec()], new_parent, usize::MAX)?
            .pop()
    }

    /// Depth-first visit of every entity with its index path.
    pub fn walk(&self, mut f: impl FnMut(&[usize], &Entity)) {
        fn rec(list: &[Entity], path: &mut Vec<usize>, f: &mut dyn FnMut(&[usize], &Entity)) {
            for (i, e) in list.iter().enumerate() {
                tally::visit();
                path.push(i);
                f(path, e);
                rec(&e.children, path, f);
                path.pop();
            }
        }
        rec(&self.entities, &mut Vec::new(), &mut f);
    }

    /// A name not used by any entity: `base`, `base-2`, `base-3`, ...
    pub fn unique_name(&self, base: &str) -> String {
        clip::Names::of(self).unique(base)
    }
}

/// Where every pretty RON text of the engine starts from: its lines end by `\n`
/// on every system, while ron's own default is `\r\n` on Windows.
pub fn pretty_config() -> ron::ser::PrettyConfig {
    ron::ser::PrettyConfig::new().new_line("\n")
}

/// Pretty RON with stable formatting (diffable).
pub(crate) fn to_ron_pretty<T: Serialize>(value: &T) -> String {
    let config = pretty_config().struct_names(false);
    ron::ser::to_string_pretty(value, config).expect("serialization cannot fail")
}

/// `text`, a file whose first field is its version, with `version` there.
pub(crate) fn with_version(text: String, version: u32) -> String {
    const FIELD: &str = "version: ";
    let Some(at) = text.find(FIELD).map(|i| i + FIELD.len()) else {
        return text;
    };
    let digits = text[at..].bytes().take_while(u8::is_ascii_digit).count();
    format!("{}{version}{}", &text[..at], &text[at + digits..])
}

/// The entities at `e` and below it, hidden or not, whose two rotations
/// disagree ([`Transform::rotation_mismatch`]), each message with the
/// entity's name path (`parent` is what comes before it). What an instance
/// gives a part of its prefab (from `prefabs`) is looked at too, the prefab
/// itself on its own.
pub fn rotation_mismatches(
    e: &Entity,
    parent: &str,
    prefabs: &std::collections::BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    let name = match parent {
        "" => e.name.clone(),
        _ => format!("{parent}/{}", e.name),
    };
    own_rotation_mismatches(e, &name, prefabs, out);
    for c in &e.children {
        rotation_mismatches(c, &name, prefabs, out);
    }
}

/// [`rotation_mismatches`] of `e`, whose name path is `name`, and of what its
/// instance adds; not of what is below it.
fn own_rotation_mismatches(
    e: &Entity,
    name: &str,
    prefabs: &std::collections::BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    let own = e.transform.rotation_mismatch();
    out.extend(own.map(|p| format!("{name}: {p}")));
    for (inst, prefab) in e
        .prefab
        .iter()
        .filter_map(|i| Some((i, prefabs.get(&i.path)?)))
    {
        for o in inst.overrides.iter().filter(|o| o.transform.quat.is_some()) {
            let part = prefab::find_by_name_path_ref(&prefab.root, &o.target);
            let wrong = part.and_then(|p| o.transform.over(p.transform).rotation_mismatch());
            out.extend(wrong.map(|p| format!("{name}: the override of `{}`: {p}", o.target)));
        }
        for (at, a) in inst.added_at(name, &prefab.root.name) {
            rotation_mismatches(a, &at, prefabs, out);
        }
    }
}

/// What the file does with `e`, whose name path is `name`, and maybe was not
/// meant to: [`prefab::ambiguous_overrides`], [`prefab::first_block_overrides`],
/// [`prefab::looks_of_nothing`] and [`rotation_mismatches`]. Not of what is
/// below it, so a tool that goes through a scene knows whose each message is.
pub fn entity_notes(
    e: &Entity,
    name: &str,
    prefabs: &std::collections::BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    prefab::own_ambiguous_overrides(e, name, prefabs, out);
    prefab::own_first_block_overrides(e, name, prefabs, out);
    prefab::own_looks_of_nothing(e, name, prefabs, out);
    own_rotation_mismatches(e, name, prefabs, out);
}

/// The `quat`s `e` has that are no rotation ([`Transform::quat_problem`]):
/// its own and the ones an instance gives a part of its prefab, each message
/// with the name path [`resolve()`] has for it (`name` is `e`'s). Not of what
/// is below it.
pub fn rotation_errors(
    e: &Entity,
    name: &str,
    prefabs: &std::collections::BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    let own = e.transform.quat_problem();
    out.extend(own.map(|p| format!("{name}: {p}")));
    let Some((inst, prefab)) = e
        .prefab
        .as_ref()
        .and_then(|i| Some((i, prefabs.get(&i.path)?)))
    else {
        return;
    };
    for o in inst.overrides.iter().filter(|o| o.transform.quat.is_some()) {
        let part = prefab::find_by_name_path_ref(&prefab.root, &o.target);
        let wrong = part.and_then(|p| o.transform.over(p.transform).quat_problem());
        let Some(p) = wrong else { continue };
        let at = prefab::part_path(name, &prefab.root.name, &o.target);
        out.push(format!("{at}: {p}"));
    }
    // What the instance adds is in nobody else's file.
    fn below(
        e: &Entity,
        parent: &str,
        prefabs: &std::collections::BTreeMap<String, Prefab>,
        out: &mut Vec<String>,
    ) {
        let name = format!("{parent}/{}", e.name);
        rotation_errors(e, &name, prefabs, out);
        for c in &e.children {
            below(c, &name, prefabs, out);
        }
    }
    for (at, a) in inst.added_at(name, &prefab.root.name) {
        below(a, &at, prefabs, out);
    }
}

/// Does `e`, or anything below it, have an exact rotation?
pub(crate) fn uses_quat(e: &Entity) -> bool {
    let overrides = e.prefab.iter().flat_map(|i| &i.overrides);
    e.transform.quat.is_some()
        || overrides.into_iter().any(|o| o.transform.quat.is_some())
        || e.children.iter().any(uses_quat)
}

/// Does it, or something under it, use what v16 added: an instance's own model
/// or light for a part, a part it removes or adds?
pub(crate) fn uses_parts(e: &Entity) -> bool {
    let mut overrides = e.prefab.iter().flat_map(|i| &i.overrides);
    overrides.any(|o| o.model.is_some() || o.light.is_some() || o.removed || !o.added.is_empty())
        || e.children.iter().any(uses_parts)
}

/// Does it, or something under it, use what v13 added: `blocks`, a block that
/// is off, an instance's override of a block?
pub(crate) fn uses_blocks(e: &Entity) -> bool {
    let overrides = e.prefab.iter().flat_map(|i| &i.overrides);
    !e.blocks.is_empty()
        || e.props.as_ref().is_some_and(|p| !p.enabled)
        || overrides.into_iter().any(|o| !o.blocks.is_empty())
        || e.children.iter().any(uses_blocks)
}

/// Does it, or something under it, use a type of field that v14 added?
pub(crate) fn uses_types(e: &Entity) -> bool {
    let overrides = e.prefab.iter().flat_map(|i| &i.overrides);
    let changed = overrides.flat_map(|o| {
        o.props
            .iter()
            .chain(o.blocks.iter().flat_map(|b| &b.fields))
    });
    let own = e.blocks().flat_map(|b| &b.fields);
    own.chain(changed).any(|f| f.value.is_new_type()) || e.children.iter().any(uses_types)
}

/// `new` as text over the text it came from: see [`Scene::to_ron_over`].
pub(crate) fn rewrite<T: PartialEq>(
    disk: &str,
    versions: std::ops::RangeInclusive<u32>,
    new: &T,
    read: fn(&str) -> Result<T, String>,
    write: fn(&T) -> String,
) -> String {
    let after = write(new);
    let over = || {
        let version = version_of(disk).ok()?;
        if !versions.contains(&version) {
            return None;
        }
        // (What the file says, for it to be a difference.)
        let before = with_version(write(&read(disk).ok()?), version);
        splice::over(disk, &before, &after).filter(|t| read(t).as_ref() == Ok(new))
    };
    over().unwrap_or(after)
}

pub(crate) fn write_text(path: &std::path::Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[derive(Deserialize)]
struct VersionOnly {
    version: u32,
}

/// The version a file says it has. It is the first field, and is read alone
/// (what comes before it, comments and `#![enable(..)]`, is passed over):
/// `ron` takes a time that grows with the square of the file to pass over the
/// numbers of fields nobody asked for (two minutes for 10,000 entities).
fn version_of(text: &str) -> Result<u32, ron::error::SpannedError> {
    if let Some((key, value)) = splice::first_field(text)
        && key == "version"
        && let Ok(v) = value.parse()
    {
        return Ok(v);
    }
    ron::from_str::<VersionOnly>(text).map(|v| v.version)
}

/// The v1 schema (2D, flat), kept only to migrate old files.
mod v1 {
    use serde::Deserialize;

    #[derive(Deserialize)]
    pub struct Scene {
        pub name: String,
        #[serde(default)]
        pub entities: Vec<Entity>,
    }

    #[derive(Deserialize)]
    pub struct Entity {
        pub name: String,
        #[serde(default)]
        pub transform: Transform2D,
        #[serde(default)]
        pub sprite: Option<super::SpriteComponent>,
    }

    #[derive(Deserialize)]
    pub struct Transform2D {
        pub pos: [f32; 2],
        pub scale: [f32; 2],
        /// Radians.
        pub rotation: f32,
    }

    impl Default for Transform2D {
        fn default() -> Self {
            Transform2D {
                pos: [0.0; 2],
                scale: [1.0; 2],
                rotation: 0.0,
            }
        }
    }

    impl Scene {
        pub fn migrate(self) -> super::Scene {
            let mut scene = super::Scene::new(self.name);
            scene.entities = self
                .entities
                .into_iter()
                .map(|e| {
                    let mut out = super::Entity::new(e.name);
                    out.transform = super::Transform {
                        pos: [e.transform.pos[0], e.transform.pos[1], 0.0],
                        rot: [0.0, 0.0, e.transform.rotation.to_degrees()],
                        quat: None,
                        scale: [e.transform.scale[0], e.transform.scale[1], 1.0],
                    };
                    out.sprite = e.sprite;
                    out
                })
                .collect();
            scene
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The version read alone is the one `ron` reads.
    #[test]
    fn the_version_is_read_from_the_first_field_or_wherever_it_is() {
        // Read alone, an extension line before it or not.
        for text in [
            "(version: 12, name: \"a\")",
            "// c\n#![enable(implicit_some)]\n#![enable(unwrap_newtypes)] /* d */ (version: 12)",
        ] {
            let first = splice::first_field(text);
            assert_eq!(first, Some(("version".into(), "12".into())), "{text}");
        }
        for (text, want) in [
            ("(version: 11, name: \"a\")", 11),
            (
                "// (version: 3)\n/* ( */ ( // x\n version /* : 4 */ : 12\n , name: \"a\")",
                12,
            ),
            ("(version: 7)", 7),
            ("(version: 0x0b, name: \"a\")", 11),
            ("(name: \"version: 5\", version: 6)", 6),
            ("#![enable(implicit_some)]\n(version: 8, name: \"a\")", 8),
        ] {
            assert_eq!(version_of(text), Ok(want), "{text}");
            let ron = ron::from_str::<VersionOnly>(text).unwrap();
            assert_eq!(ron.version, want, "{text}");
        }
        for text in [
            "",
            "(",
            "(version: x)",
            "(version: 1.5)",
            "(name: \"a\")",
            "[1]",
        ] {
            assert!(version_of(text).is_err(), "{text}");
        }
    }

    #[test]
    fn ambient_occlusion_is_optional_defaulted_and_round_trips() {
        // Absent: the field is not written, and nothing changes.
        let plain = Scene::new("plain");
        assert!(!plain.to_ron().contains("ao:"));
        assert_eq!(plain.environment.core_ao(), None);
        // `Some(())`: every field takes its default.
        let text = "(version: 3, name: \"a\", environment: (ao: Some(())))";
        let scene = Scene::from_ron(text).unwrap();
        assert_eq!(scene.environment.ao, Some(AmbientOcclusionDef::default()));
        assert_eq!(
            scene.environment.core_ao(),
            Some(trino_core::AmbientOcclusion::DEFAULT)
        );
        // Tuned, then disabled: the tuning stays in the file, the pass goes.
        let mut tuned = Scene::new("tuned");
        tuned.environment.ao = Some(AmbientOcclusionDef {
            enabled: false,
            radius: 1.25,
            intensity: 1.5,
            bias: 0.05,
            quality: AoQualityDef::High,
        });
        let back = Scene::from_ron(&tuned.to_ron()).unwrap();
        assert_eq!(back, tuned);
        assert_eq!(back.environment.core_ao(), None);
        tuned.environment.ao.as_mut().unwrap().enabled = true;
        let ao = tuned.environment.core_ao().unwrap();
        assert_eq!(ao.radius, 1.25);
        assert_eq!(ao.quality, trino_core::AoQuality::High);
        assert_eq!(ao.quality.samples(), 32);
    }

    #[test]
    fn post_and_glow_are_optional_defaulted_and_round_trip() {
        let plain = Scene::new("plain");
        assert!(!plain.to_ron().contains("post") && !plain.to_ron().contains("glow"));
        assert_eq!(plain.environment.core_post(), None);
        // The issue's own line parses.
        let text = "(version: 7, name: \"a\", environment: (post: Some((exposure: 1.0, \
                    tonemap: AgX, bloom: Some((threshold: 1.0, intensity: 0.6)), \
                    grading: Some(\"luts/dusk\"), vignette: 0.2))), \
                    entities: [(name: \"lamp\", glow: Some(()))])";
        let scene = Scene::from_ron(text).unwrap();
        let p = scene.environment.core_post().unwrap();
        assert_eq!(p.tonemap, trino_core::Tonemap::AgX);
        assert_eq!(p.bloom.unwrap().threshold, 1.0);
        assert_eq!(p.bloom.unwrap().radius, trino_core::Bloom::DEFAULT.radius);
        assert_eq!(p.grading, Some(trino_core::LutId::of("luts/dusk")));
        assert_eq!(p.vignette, 0.2);
        let g = scene.entities[0].glow.as_ref().unwrap().core();
        assert_eq!(g, trino_core::Glow::new(0.5, trino_core::Color::WHITE));
        assert_eq!(Scene::from_ron(&scene.to_ron()).unwrap(), scene);
        // Off keeps the tuning; unknown fields are errors.
        let mut off = scene.clone();
        off.environment.post.as_mut().unwrap().enabled = false;
        assert_eq!(off.environment.core_post(), None);
        assert!(
            Scene::from_ron("(version: 7, name: \"a\", environment: (post: Some((bloon: 1.0))))")
                .is_err()
        );
        // The consoles' bake grades the environment's colors.
        let mut lut = trino_core::Lut::header(2).to_vec();
        for i in 0..8u32 {
            let (r, g, b) = (i & 1, (i >> 1) & 1, (i >> 2) & 1);
            lut.extend([
                255 * (1 - r) as u8,
                255 * (1 - g) as u8,
                255 * (1 - b) as u8,
            ]);
        }
        let lut = trino_core::Lut::parse(&lut).unwrap();
        let mut env = Environment {
            clear: [255, 0, 0],
            fog: Some(FogDef {
                color: [0, 255, 0],
                near: 1.0,
                far: 2.0,
            }),
            ..Environment::default()
        };
        env.light.color = [255, 255, 255];
        let g = env.graded(&lut);
        assert_eq!(g.clear, [0, 255, 255]);
        assert_eq!(g.fog.unwrap().color, [255, 0, 255]);
        assert_eq!(g.light.color, [0, 0, 0]);
    }

    #[test]
    fn stereo_is_optional_defaulted_and_round_trips() {
        let plain = Scene::new("plain");
        assert!(!plain.to_ron().contains("stereo"));
        assert_eq!(plain.environment.core_stereo(), None);
        let text = "(version: 7, name: \"a\", environment: (stereo: Some(())))";
        let scene = Scene::from_ron(text).unwrap();
        assert_eq!(scene.environment.stereo, Some(StereoDef::default()));
        let s = scene.environment.core_stereo().unwrap();
        assert!(s.enabled && s.slider.is_none());
        assert_eq!((s.max_separation, s.convergence), (0.06, 4.0));
        assert_eq!(s.policy, trino_core::StereoPolicy::Auto);
        // The issue's own line parses.
        let text = "(version: 7, name: \"a\", environment: (stereo: Some((enabled: true, \
                    max_separation: 0.06, convergence: 4.0))))";
        assert!(
            Scene::from_ron(text)
                .unwrap()
                .environment
                .core_stereo()
                .is_some()
        );
        let mut tuned = Scene::new("tuned");
        tuned.environment.stereo = Some(StereoDef {
            enabled: false,
            max_separation: 0.1,
            convergence: 6.5,
            policy: StereoPolicyDef::Always,
            budget_us: 33_333,
        });
        let back = Scene::from_ron(&tuned.to_ron()).unwrap();
        assert_eq!(back, tuned);
        assert_eq!(back.environment.core_stereo(), None, "off keeps the tuning");
        // A misspelt field is an error, not a silent default.
        let bad = "(version: 7, name: \"a\", environment: (stereo: Some((convergance: 3.0))))";
        assert!(Scene::from_ron(bad).is_err());
    }

    #[test]
    fn shadows_are_optional_defaulted_and_round_trip() {
        // Absent: neither field is written; nothing casts.
        let plain = Scene::new("plain");
        let text = plain.to_ron();
        assert!(!text.contains("shadows:") && !text.contains("shadow:"));
        assert_eq!(plain.environment.core_shadows(), None);
        // `Some(())` everywhere: the defaults (an Auto caster, a
        // half-meter blob, receiving nothing).
        let text = "(version: 7, name: \"a\", environment: (shadows: Some(())), \
                    entities: [(name: \"e\", shadow: Some(()))])";
        let scene = Scene::from_ron(text).unwrap();
        assert_eq!(scene.environment.shadows, Some(ShadowsDef::default()));
        assert_eq!(
            scene.environment.core_shadows(),
            Some(trino_core::ShadowSettings::DEFAULT)
        );
        let c = scene.entities[0].shadow.unwrap();
        assert_eq!(c, ShadowComponent::default());
        assert_eq!(c.core(), trino_core::ShadowCast::auto(0.5));
        // Tuned, then off: the tuning stays in the file, the shadows go.
        let mut tuned = Scene::new("tuned");
        tuned.environment.shadows = Some(ShadowsDef {
            enabled: false,
            tier_max: ShadowTierDef::Planar,
            map_size: 1024,
            distance: 25.0,
            softness: 90,
            color: [10, 20, 30, 120],
            soft_growth: 0.15,
            fade_distance: 3.0,
            normal_bias: 1.25,
            cascades: 1,
            cascade_split: 0.75,
        });
        let mut floor = Entity::new("floor");
        floor.shadow = Some(ShadowComponent {
            cast: ShadowCastDef::None,
            receive: true,
            ..Default::default()
        });
        let mut ball = Entity::new("ball");
        ball.shadow = Some(ShadowComponent {
            cast: ShadowCastDef::Blob,
            radius: 0.3,
            receive: false,
            unshadowed: false,
        });
        tuned.entities = vec![floor, ball];
        let text = tuned.to_ron();
        assert!(text.contains("receive: true"));
        assert_eq!(text.matches("receive:").count(), 1, "false is not written");
        let back = Scene::from_ron(&text).unwrap();
        assert_eq!(back, tuned);
        assert_eq!(back.environment.core_shadows(), None);
        tuned.environment.shadows.as_mut().unwrap().enabled = true;
        let s = tuned.environment.core_shadows().unwrap();
        assert_eq!(s.tier_max, trino_core::ShadowTier::Planar);
        assert_eq!((s.map_size, s.distance, s.softness), (1024, 25.0, 90));
        assert_eq!(s.color, trino_core::Color::rgba(10, 20, 30, 120));
        assert_eq!((s.soft_growth, s.fade_distance), (0.15, 3.0));
        assert_eq!(s.normal_bias, 1.25);
        assert!(text.contains("soft_growth: 0.15") && text.contains("fade_distance: 3.0"));
        let mut plain = Scene::new("plain");
        plain.environment.shadows = Some(ShadowsDef::default());
        let plain = plain.to_ron();
        assert!(plain.contains("softness") && !plain.contains("soft_growth"));
        assert!(!plain.contains("fade_distance"), "0 is not written");
        assert!(!plain.contains("normal_bias"), "0 is not written");
        let casts: Vec<_> = tuned
            .entities
            .iter()
            .map(|e| e.shadow.unwrap().core())
            .collect();
        assert_eq!(
            casts,
            [
                trino_core::ShadowCast::None,
                trino_core::ShadowCast::Blob { radius: 0.3 }
            ]
        );
        // Every kind maps to its engine cast.
        let cast = |cast| ShadowComponent {
            cast,
            radius: 0.0,
            receive: false,
            unshadowed: false,
        };
        assert_eq!(
            cast(ShadowCastDef::Mesh).core(),
            trino_core::ShadowCast::Mesh
        );
        assert_eq!(
            cast(ShadowCastDef::Auto).core(),
            trino_core::ShadowCast::Auto { blob_radius: 0.0 },
            "0: no blob on the blob tier"
        );
        for t in ShadowTierDef::ALL {
            assert_eq!(t.core().key(), format!("{t:?}").to_lowercase());
        }
    }

    #[test]
    fn cascades_are_a_v18_field_and_default_to_one_map() {
        let mut scene = Scene::new("street");
        scene.environment.shadows = Some(ShadowsDef::default());
        // One map writes nothing new and keeps the file's version.
        let text = scene.to_ron();
        assert!(!text.contains("cascade"), "{text}");
        assert!(text.contains("version: 11"), "{text}");
        assert_eq!(scene.environment.core_shadows().unwrap().cascades, 1);
        let s = scene.environment.shadows.as_mut().unwrap();
        (s.cascades, s.cascade_split) = (3, 0.5);
        let text = scene.to_ron();
        assert!(text.contains("version: 18") && text.contains("cascades: 3"));
        let back = Scene::from_ron(&text).unwrap();
        assert_eq!(back, scene);
        let core = back.environment.core_shadows().unwrap();
        assert_eq!((core.cascades, core.cascade_split), (3, 0.5));
        // 0 is the quality preset's count, and a v18 file too.
        scene.environment.shadows.as_mut().unwrap().cascades = 0;
        assert!(scene.to_ron().contains("cascades: 0"));
        assert!(scene.to_ron().contains("version: 18"));
        // Out of range: the message names the field.
        for (field, want) in [
            ("cascades: 5", "shadows.cascades is 5"),
            ("cascade_split: 1.5", "shadows.cascade_split is 1.5"),
        ] {
            let text = format!(
                "(version: 18, name: \"a\", environment: (shadows: Some(({field}))), entities: [])"
            );
            let err = Scene::from_ron(&text).unwrap_err();
            assert!(err.contains(want), "{err}");
        }
    }

    #[test]
    fn shadow_settings_out_of_range_are_clamped() {
        let def = ShadowsDef {
            map_size: 300,
            distance: 0.0,
            ..ShadowsDef::default()
        };
        let s = def.core();
        assert_eq!(s.map_size, 512, "a power of two");
        assert_eq!(s.distance, 1.0);
        let big = ShadowsDef {
            map_size: 60000,
            distance: f32::NAN,
            ..ShadowsDef::default()
        };
        assert_eq!(big.core().map_size, 4096);
        assert_eq!(
            big.core().distance,
            trino_core::ShadowSettings::DEFAULT.distance
        );
    }

    #[test]
    fn v6_scenes_load_as_current_without_shadows() {
        let text = r#"(version: 6, name: "old", environment: (ao: Some(())),
            entities: [(name: "rock", model: Some((path: "models/rock")))])"#;
        let scene = Scene::from_ron(text).unwrap();
        assert_eq!(scene.version, SCENE_VERSION);
        assert_eq!((SCENE_BASE_VERSION, SCENE_VERSION), (11, 18));
        assert_eq!(scene.environment.shadows, None);
        assert!(scene.entities[0].shadow.is_none());
        assert!(scene.environment.ao.is_some(), "the rest kept");
        // Saved as the current version, it reloads the same.
        let saved = scene.to_ron();
        assert!(saved.contains("version: 11"));
        assert_eq!(Scene::from_ron(&saved).unwrap(), scene);
    }

    #[test]
    fn ambient_occlusion_out_of_range_values_are_clamped() {
        let def = AmbientOcclusionDef {
            intensity: 7.0,
            radius: 0.0,
            ..AmbientOcclusionDef::default()
        };
        let ao = def.core();
        assert_eq!(ao.intensity, 2.0);
        assert!(ao.radius > 0.0);
    }

    fn sample() -> Scene {
        let mut scene = Scene::new("level-1");
        let mut player = Entity::new("player");
        player.transform.pos = [144.0, 104.0, 0.0];
        player.sprite = Some(SpriteComponent::new("sprites/player"));
        scene.entities.push(player);
        let mut house = Entity::new("house").with_model(ModelComponent {
            material: Some("materials/brick".into()),
            ..ModelComponent::new("models/house")
        });
        house.children.push(Entity::new("door").at([0.0, 0.0, 1.0]));
        house.tags.push("building".into());
        scene.entities.push(house);
        scene
    }

    #[test]
    fn round_trip_is_lossless_and_stable() {
        let scene = sample();
        let text = scene.to_ron();
        let back = Scene::from_ron(&text).unwrap();
        assert_eq!(scene, back);
        // And stable: serializing again yields identical text (diffable).
        assert_eq!(text, back.to_ron());
    }

    #[test]
    fn missing_optional_fields_get_defaults() {
        let text = r#"(version: 3, name: "min", entities: [(name: "e")])"#;
        let scene = Scene::from_ron(text).unwrap();
        let e = &scene.entities[0];
        assert_eq!(e.transform, Transform::default());
        assert!(e.visible && e.sprite.is_none() && e.children.is_empty());
        assert_eq!(scene.environment, Environment::default());
    }

    #[test]
    fn v1_scenes_migrate_to_v2() {
        let text = r#"(
            version: 1,
            name: "old",
            entities: [(
                name: "player",
                transform: (pos: (144.0, 104.0), scale: (2.0, 1.0), rotation: 3.14159265),
                sprite: Some((path: "sprites/player", flip_x: true)),
            )],
        )"#;
        let scene = Scene::from_ron(text).unwrap();
        assert_eq!(scene.version, SCENE_VERSION);
        let e = &scene.entities[0];
        assert_eq!(e.transform.pos, [144.0, 104.0, 0.0]);
        assert_eq!(e.transform.scale, [2.0, 1.0, 1.0]);
        assert!((e.transform.rot[2] - 180.0).abs() < 1e-3);
        assert!(e.sprite.as_ref().unwrap().flip_x);
        // Migrated scenes save as v2 and reload identically.
        assert_eq!(Scene::from_ron(&scene.to_ron()).unwrap(), scene);
    }

    #[test]
    fn newer_version_is_rejected_with_guidance() {
        let text = r#"(version: 99, name: "future", entities: [])"#;
        let err = Scene::from_ron(text).unwrap_err();
        assert!(err.contains("update Trino"), "{err}");
    }

    #[test]
    fn sprite_id_matches_core_hash() {
        let sprite = SpriteComponent::new("sprites/player");
        assert_eq!(sprite.sprite_id(), SpriteId::from_path("sprites/player"));
    }

    #[test]
    fn draw_names_join_the_ancestors() {
        let scene = sample();
        let house = scene.get(&[1]).unwrap().name.clone();
        assert_eq!(scene.draw_name(&[1, 0]), Some(format!("{house}/door")));
        assert_eq!(
            scene.find_draw_name(&format!("{house}/door")),
            Some(vec![1, 0])
        );
        assert_eq!(scene.find_draw_name("door"), None);
        assert_eq!(scene.draw_name(&[9]), None);
    }

    #[test]
    fn tree_editing_paths() {
        let mut scene = sample();
        assert_eq!(scene.get(&[1, 0]).unwrap().name, "door");
        // Reparent the player under the house.
        let new = scene.reparent(&[0], Some(&[1])).unwrap();
        assert_eq!(new, vec![0, 1]);
        assert_eq!(scene.get(&[0, 1]).unwrap().name, "player");
        // Cannot move a parent into its own child.
        assert!(scene.reparent(&[0], Some(&[0, 0])).is_none());
        // Back to the root.
        let back = scene.reparent(&[0, 1], None).unwrap();
        assert_eq!(back, vec![1]);
        let mut names = Vec::new();
        scene.walk(|p, e| names.push((p.to_vec(), e.name.clone())));
        assert_eq!(names.len(), 3);
        assert_eq!(scene.unique_name("door"), "door-2");
        assert_eq!(scene.unique_name("tree"), "tree");
    }
}
