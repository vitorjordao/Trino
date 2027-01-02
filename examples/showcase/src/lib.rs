//! showcase — the editor's demo scene (`scenes/showcase.scene.ron`) as a
//! small portable game: walk the hero around the plaza, bump into crates,
//! pillars, rocks and trees, collect the five coins and reach the goal.
//! Run it on PC with `TRINO_GAME=showcase cargo run -p trino-app-pc`; the
//! N64/3DS self-tests play it with a scripted run (`run_demo`), and
//! `xtask/tests/showcase_render.rs` proves the exported data renders
//! exactly like the editor.
//!
//! Everything the game needs comes from the scene, authored in the editor
//! (or as text) and exported to `no_std` Rust data:
//!
//! ```text
//! cargo xtask scene export scenes/showcase.scene.ron examples/showcase/src/showcase_gen.rs
//! ```
//!
//! - **Collision from the scene**: entities carry `collider` components
//!   (boxes, spheres, `Auto` = the model's box); solid ones block the hero
//!   through `trino_core::physics::move_aabb`.
//! - **Runtime entities**: the nodes become an `EntityStore`; coins are
//!   trigger colliders, despawned when touched; the hero is the entity
//!   tagged `player`, moved every frame.
//! - Game logic finds things by **name and tag** (`spawn`, `coin`,
//!   `player`, `goal`, `water`, `patrol`, `pushable`), never by hardcoded
//!   positions.
//! - **Authored data** (issue #174, ADR 0053): the warp pad's three fields
//!   (`to`, an entity reference, `lift` and `keep_speed`) are `props` the scene
//!   carries (`PROPS` in the exported code, `BakedScene::props` in the baked
//!   scene); the game reads them once, at reset, and never looks a node up by
//!   a hard-coded name for them.
//! - **The river** (issue #49, [`river`]): the hero and a patrolling robot
//!   wade through it, the hero can shove the loose crate off the bank and
//!   watch it float away. Whatever enters the water starts a ripple
//!   (`trino_core::RippleBuffer`, handed to `Renderer::set_water`), a burst
//!   of droplets and a positional splash; wading keeps rippling. The water
//!   surface itself is a material (`materials/water`): swell, flow, Fresnel
//!   and glint, drawn by each target's tier (ADR 0015).
//!
//! `xtask/tests/scene_codegen.rs` fails CI when the generated file drifts
//! from the scene.
//!
//! Controls: stick/d-pad walk (camera-relative), A jump, L/R orbit; the
//! look toggles: X camera, Y light, B fog, Select texture filter, Start
//! animation (PC: C, V, X, Right Shift, Enter).
//!
//! Two screens (3DS, and the PC's 3DS profile, `TRINO_SIM=3ds`): the top
//! shows the scene, the bottom a touch panel ([`panel`]) with live
//! renderer metrics (frame time, `Renderer::stats`) and buttons for the
//! same toggles. Single-screen targets skip it (`Renderer::on_screen`
//! says no) and draw exactly what they drew before.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]

use core::fmt::Write as _;
use trino_core::anim::{AnimGraph, AnimGraphInstance, GraphBlob, StateId};
use trino_core::math3d::{atan2, cos, sin, sqrt};
use trino_core::physics::{
    Aabb, Box3, CharacterController, MeshCollider, MeshInstance, Shape, Solid, StepReport, Surface,
    V3, move_aabb,
};
use trino_core::scene::{BakedScene, SceneNode};
use trino_core::{
    Ambience, AmbientOcclusion, Audio, BlobId, Button, Camera3, Color, Emitter, EntityId,
    EntityStore, FontId, Game, InputState, Light, Listener, Mat34, Material, ModelParams, MusicId,
    ParticleSystem, Platform, PropsSection, Renderer, RippleBuffer, Screen, ShadowPlane,
    ShadowSettings, SoundId, SpriteId, TextAlign, TextBuf, TextParams, Vec2, Vec3, spatialize,
};

/// Receivers a showcase level keeps (no allocator on the consoles).
pub const MAX_RECEIVERS: usize = 8;

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub mod lanterns;
pub mod panel;
#[cfg(not(any(target_os = "none", target_os = "horizon", target_family = "wasm")))]
mod play;
pub mod river;

#[allow(clippy::all)]
// (The consoles' builds don't read its `LIGHTS`.)
#[cfg_attr(any(target_os = "none", target_os = "horizon"), allow(dead_code))]
#[rustfmt::skip]
mod scene {
    include!("showcase_gen.rs");
}

/// The same scene with its N64 variants (`platforms`, ADR 0009): what the
/// N64 build plays, and what the host's N64 predictions draw.
#[allow(clippy::all, dead_code)]
#[rustfmt::skip]
mod scene_n64 {
    include!("showcase_gen_n64.rs");
}

pub use scene::{NODES, PROPS};
pub use scene_n64::{NODES as NODES_N64, PROPS as PROPS_N64};

/// The exported scene's camera, light, ambient occlusion, stereo and
/// clear color.
pub mod scene_consts {
    pub use super::scene::{AO, CAMERA, CLEAR, LIGHT, POST, STEREO};
}

/// Live entities: the whole exported scene fits (129 nodes; the warp pad's
/// two markers, issue #174, took the 128 the scene had filled but two).
pub const CAPACITY: usize = 130;
const FONT: FontId = FontId::from_path("fonts/trino5x7");
/// The same scene baked as data (`[scenes.showcase]` in the manifest).
pub const BAKED: BlobId = BlobId::from_path("scenes/showcase");
const HERO_HALF: Vec3 = Vec3::new(0.35, 0.6, 0.35);
const GRAVITY: f32 = 22.0;
const JUMP: f32 = 8.0;
const SPEED: f32 = 4.5;
const COIN_SOUND: SoundId = SoundId::from_path("sounds/coin");
/// All coins collected: a fanfare over the music (stinger).
const FANFARE: MusicId = MusicId::from_path("music/fanfare");

/// Coin pickup sparkles: a short, bright burst that rises and fades.
const SPARKS: Emitter = Emitter {
    sprite: SpriteId::from_path("sprites/fx_spark"),
    rate: 0.0,
    life: (0.35, 0.6),
    speed: (1.5, 3.0),
    direction: Vec3::new(0.0, 1.0, 0.0),
    spread: 1.1,
    gravity: Vec3::new(0.0, -6.0, 0.0),
    size: (0.35, 0.05),
    color: (Color::rgb(255, 240, 120), Color::rgba(255, 160, 40, 255)),
    ..Emitter::DEFAULT
};

/// Splash droplets where something enters the river: a quick crown of
/// drops that falls back.
const SPLASH: Emitter = Emitter {
    sprite: SpriteId::from_path("sprites/fx_drop"),
    rate: 0.0,
    life: (0.35, 0.7),
    speed: (2.0, 3.6),
    direction: Vec3::new(0.0, 1.0, 0.0),
    spread: 0.85,
    gravity: Vec3::new(0.0, -11.0, 0.0),
    size: (0.18, 0.06),
    color: (
        Color::rgba(235, 248, 255, 235),
        Color::rgba(170, 215, 255, 60),
    ),
    ..Emitter::DEFAULT
};
const SPLASH_SOUND: SoundId = SoundId::from_path("sounds/water_splash");
/// Crest height of the ripple a body makes entering the water (scaled up
/// by how fast it falls) and while it wades, every `WADE_EVERY` seconds.
const RIPPLE_ENTER: f32 = 0.07;
const RIPPLE_WADE: f32 = 0.03;
const WADE_EVERY: f32 = 0.32;
/// Wading slows a walker down.
const WADE_SPEED: f32 = 0.6;
/// The patrolling robot's pace and the loose crate's drift.
const PATROL_SPEED: f32 = 1.1;
const DRIFT_SPEED: f32 = 0.8;
const CRATE_HALF: f32 = 0.5;

/// Physics substep: small steps keep fast falls from tunneling.
const STEP: f32 = 1.0 / 120.0;

/// A body that can enter the water: wet last frame, time to its next
/// wading ripple.
#[derive(Clone, Copy, Default)]
struct Wader {
    wet: bool,
    timer: f32,
}

/// What happened to a body and the water this frame.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Contact {
    /// Entered the water at this point, this hard (0..1).
    Splash(Vec3, f32),
    /// Wading: a small ripple here.
    Wade(Vec3),
}

impl Wader {
    /// Track a body standing (or falling) at `feet`, moving horizontally
    /// at `speed` with vertical velocity `vy`.
    fn step(&mut self, feet: Vec3, speed: f32, vy: f32, dt: f32) -> Option<Contact> {
        let wet = river::wading_depth(feet) > 0.02;
        let was = core::mem::replace(&mut self.wet, wet);
        if wet && !was {
            self.timer = WADE_EVERY;
            let hard = (0.4 + -vy * 0.12).clamp(0.4, 1.0);
            let at = Vec3::new(feet.x, river::WATER_Y, feet.z);
            return Some(Contact::Splash(at, hard));
        }
        if wet && speed > 0.3 {
            self.timer -= dt;
            if self.timer <= 0.0 {
                self.timer += WADE_EVERY;
                return Some(Contact::Wade(Vec3::new(feet.x, river::WATER_Y, feet.z)));
            }
        }
        None
    }
}

/// The warp pad (issue #174): the hero stepping on its trigger is put at
/// `to` (plus `lift` above it), keeping its speed or not. All three come
/// from the scene's authored `props` of the pad (`kind: "warp"`).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Warp {
    trigger: EntityId,
    to: Vec3,
    lift: f32,
    keep_speed: bool,
}

/// The loose crate's state (`pushable`): on the ground (pushed by the
/// hero), falling, or floating downstream until it respawns.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CrateState {
    Resting,
    Falling(f32),
    Floating,
}

pub struct ShowcaseGame {
    pub world: EntityStore<CAPACITY>,
    hero: Option<EntityId>,
    /// Hero center (the model's origin sits at its feet).
    pub pos: Vec3,
    vel: Vec3,
    pub on_ground: bool,
    pub coins: u32,
    pub total_coins: u32,
    pub reached_goal: bool,
    /// Hero heading (radians about Y); kept while standing still.
    facing: f32,
    time: f32,
    yaw: f32,
    pitch: f32,
    dist: f32,
    prev: InputState,
    screen: Vec2,
    spawn: Vec3,
    camera_fov: f32,
    light: Light,
    clear: Color,
    /// Screen-space ambient occlusion (PC native only; the exported
    /// scene's `AO`, none from a baked scene unless the host sets it).
    pub ao: Option<AmbientOcclusion>,
    /// The linear-light tier (PC and Web; ADR 0067).
    pub linear_light: Option<trino_core::lit::LinearLight>,
    /// Which draws blend in linear light (PC and Web; ADR 0068).
    pub linear_blend: Option<trino_core::lit::LinearBlend>,
    /// Stereo 3D (the 3DS top screen; the exported scene's `STEREO`, none
    /// from a baked scene unless the host sets it: TSCN carries none).
    pub stereo: Option<trino_core::StereoSettings>,
    /// Post-processing (the PC and the Web; the exported scene's `POST`,
    /// none from a baked scene unless the host sets it: TSCN carries none).
    pub post: Option<trino_core::PostSettings>,
    /// The scene's shadows and the first [`MAX_RECEIVERS`] receivers
    /// (ADR 0025: `SHADOWS`/`RECEIVERS`, or the baked scene's).
    pub shadows: Option<ShadowSettings>,
    receivers: [ShadowPlane; MAX_RECEIVERS],
    n_receivers: u8,
    /// The scene's lamps (issue #176). Left out of the consoles' builds: no
    /// scene of theirs has any.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    lamps: Lamps,
    /// Coin pickup particles (billboards).
    sparks: ParticleSystem<32>,
    /// Droplets where things enter the river.
    splash: ParticleSystem<24>,
    /// The river's ripples (`Renderer::set_water`), oldest first.
    pub ripples: RippleBuffer<{ trino_core::MAX_RIPPLES }>,
    /// Splashes so far (tests and self-tests read it).
    pub splashes: u32,
    hero_wade: Wader,
    /// The patrolling robot (tag `patrol`), its two ends and its leg.
    walker: Option<EntityId>,
    patrol: (Vec3, Vec3),
    patrol_t: f32,
    walker_wade: Wader,
    /// The warp pad the scene authors (`props` of kind `warp`), if any.
    warp: Option<Warp>,
    /// The loose crate (tag `pushable`), where it respawns, its state.
    pushable: Option<EntityId>,
    crate_home: Vec3,
    pub crate_state: CrateState,
    crate_wade: Wader,
    /// Splashes this frame, for the sounds (`update` has the audio).
    splash_sounds: (u32, Vec3),
    /// Scene sound sources (the pond) playing near the camera.
    ambience: Ambience<4>,
    /// Coins collected this frame: count and where (positional sounds).
    picked: (u32, Vec3),
    /// The look the panel (or the pad) switched: camera, light, fog,
    /// texture filter, animation clock.
    pub look: panel::Look,
    /// Smoothed frame time: the game time (`update`'s `dt`) between two
    /// `render`s, so a host that updates several times per drawn frame (a
    /// self-test drawing 1 of 32) reads as the frames it really shows.
    frame_dt: f32,
    /// Game time since the last `render`.
    dt_since_render: f32,
    /// The scene's own camera (the `SCENE` camera preset) and its yaw.
    scene_camera: Camera3,
    scene_yaw: f32,
    /// Play the N64's variant of the scene ([`NODES_N64`]): the N64
    /// build's default, and the host's N64 predictions.
    n64: bool,
    /// The robots' animation graph (issue #65, `assets/anim/robot.anim.ron`)
    /// and each animated robot's instance, started in the state named like
    /// its scene clip. Without the blob (a host with no assets) the robots
    /// play their clip at [`Self::time`] as before; with it they play the
    /// same pose through the graph.
    robot_graph: GraphBlob,
    robots: [Option<(EntityId, AnimGraphInstance)>; ROBOTS],
    /// The engine's character controller (issue #66), when the scene gives
    /// the hero a `character` body (a spawn with the component): the hero
    /// then walks with its steps, slopes, one-way platforms and mesh
    /// colliders, and the editor's Play here draws its debug overlay. The
    /// showcase's own river scene has none and keeps `move_aabb`.
    controller: Option<CharacterController<f32>>,
    /// The controller's last step, for the overlay.
    pub last_step: Option<StepReport<f32>>,
    /// Mesh colliders (`Shape::Mesh`): their blob id, its bytes and the
    /// entity they sit on, attached by the host (`attach_mesh`) or fetched
    /// from the platform; instanced per step (16 bytes a slot, not a
    /// `MeshInstance`'s 120: the N64 keeps this game in its heap).
    meshes: [Option<(u32, &'static [u8], EntityId)>; MAX_MESHES],
    /// What the editor that started the game asks of it (`play`).
    #[cfg(not(any(target_os = "none", target_os = "horizon", target_family = "wasm")))]
    follow: play::Follow,
}

/// The scene's lights and which of them light the frame.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
struct Lamps {
    lights: trino_core::SceneLights,
    picker: trino_core::LightPicker,
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
impl Lamps {
    const NONE: Lamps = Lamps {
        lights: trino_core::SceneLights::NONE,
        picker: trino_core::LightPicker::new(),
    };
}

/// Mesh colliders a scene can hold.
const MAX_MESHES: usize = 4;

/// A filler for the step's mesh list (never queried: the list is cut to
/// the placed meshes).
struct NoMesh;

impl trino_core::physics::MeshQuery<f32> for NoMesh {
    fn support(
        &self,
        _: &Box3<f32>,
        _: f32,
        _: f32,
    ) -> Option<trino_core::physics::MeshSupport<f32>> {
        None
    }
    fn blocks(&self, _: &Box3<f32>, _: f32) -> bool {
        false
    }
}

static NO_MESH: NoMesh = NoMesh;
/// The fall cap of a controller-driven hero.
const MAX_FALL: f32 = 30.0;

/// Robots the graph animates (the walker and the greeter).
const ROBOTS: usize = 2;

impl ShowcaseGame {
    pub fn new() -> Self {
        Self::with_screen(Vec2::new(320.0, 240.0))
    }

    /// [`ShowcaseGame::new`] in the N64's variant of the scene, on any
    /// target (the host's N64 work baseline and parity checks).
    pub fn n64() -> Self {
        let mut game = Self::new();
        game.n64 = true;
        game.reset(Vec2::new(320.0, 240.0));
        game
    }

    /// The exported scene this game plays: [`NODES`], or [`NODES_N64`].
    /// The N64 build names only its own table: a runtime choice linked the
    /// PC's too, ~40 KB of the base console's RAM for nothing.
    pub fn nodes(&self) -> &'static [SceneNode] {
        #[cfg(target_os = "none")]
        {
            NODES_N64
        }
        #[cfg(not(target_os = "none"))]
        if self.n64 { NODES_N64 } else { NODES }
    }

    /// The typed data of [`Self::nodes`] (`props`: `PROPS`, or `PROPS_N64`),
    /// indexed by the same node numbers.
    pub fn props(&self) -> PropsSection<'static> {
        #[cfg(target_os = "none")]
        {
            PROPS_N64
        }
        #[cfg(not(target_os = "none"))]
        if self.n64 { PROPS_N64 } else { PROPS }
    }

    /// The level from the exported code (`showcase_gen.rs`, or on the N64
    /// `showcase_gen_n64.rs`).
    pub fn with_screen(screen: Vec2) -> Self {
        #[cfg(target_os = "none")]
        let (nodes, props) = (NODES_N64, PROPS_N64);
        #[cfg(not(target_os = "none"))]
        let (nodes, props) = (NODES, PROPS);
        let mut game = Self::from_scene(
            nodes.iter().copied(),
            props,
            scene::CAMERA,
            scene::LIGHT,
            scene::CLEAR,
            screen,
        );
        game.ao = scene::AO;
        game.linear_light = scene::LINEAR_LIGHT;
        game.linear_blend = scene::LINEAR_BLEND;
        game.stereo = scene::STEREO;
        game.post = scene::POST;
        game.set_shadows(scene::SHADOWS, scene::RECEIVERS.iter().copied());
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        game.set_lights(scene::LIGHTS);
        game
    }

    /// The level's shadows: its settings and receivers (the first
    /// [`MAX_RECEIVERS`]).
    pub fn set_shadows(
        &mut self,
        shadows: Option<ShadowSettings>,
        receivers: impl IntoIterator<Item = ShadowPlane>,
    ) {
        self.shadows = shadows;
        self.n_receivers = 0;
        for (slot, r) in self.receivers.iter_mut().zip(receivers) {
            *slot = r;
            self.n_receivers += 1;
        }
    }

    /// The lights the level's nodes carry (`LIGHTS`, or the baked scene's).
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn set_lights(&mut self, lights: trino_core::SceneLights) {
        self.lamps = Lamps {
            lights,
            ..Lamps::NONE
        };
    }

    // snippet: baked-scene
    /// The level from the baked `TSCN` blob — the same scene loaded at
    /// runtime (data-driven levels; no rebuild to change the layout).
    pub fn from_baked(baked: &BakedScene, screen: Vec2) -> Self {
        let mut game = Self::from_scene(
            baked.nodes(),
            baked.props_section(),
            baked.camera(),
            baked.light(),
            baked.clear(),
            screen,
        );
        game.set_shadows(baked.shadows(), baked.receivers());
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        game.set_lights(baked.lights());
        game
    }
    // snippet: end

    pub fn from_scene(
        nodes: impl IntoIterator<Item = SceneNode>,
        props: PropsSection<'static>,
        camera: Camera3,
        light: Light,
        clear: Color,
        screen: Vec2,
    ) -> Self {
        // Every field is set by `reset_from_scene`; the store is filled in
        // place (no temporary copy of the bulk of the state).
        let mut game = Self::blank();
        game.reset_from_scene(nodes, props, camera, light, clear, screen);
        game
    }

    /// An empty game (no scene): what [`Self::reset`] fills in. `const`, so
    /// consoles copy it from a `static` straight into a box and reset it
    /// there — the game (~25 KB) never sits on the N64's 64 KB stack.
    pub const fn blank() -> Self {
        ShowcaseGame {
            world: EntityStore::new(),
            hero: None,
            pos: Vec3::ZERO,
            vel: Vec3::ZERO,
            on_ground: false,
            coins: 0,
            total_coins: 0,
            reached_goal: false,
            facing: 0.0,
            time: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            dist: 0.0,
            prev: InputState::IDLE,
            screen: Vec2::ZERO,
            spawn: Vec3::ZERO,
            camera_fov: 1.0,
            light: trino_core::DEFAULT_LIGHT,
            clear: Color::BLACK,
            ao: None,
            linear_light: None,
            linear_blend: None,
            stereo: None,
            post: None,
            shadows: None,
            receivers: [ShadowPlane::ground(0.0); MAX_RECEIVERS],
            n_receivers: 0,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            lamps: Lamps::NONE,
            sparks: ParticleSystem::new(SPARKS, 0x5EED),
            splash: ParticleSystem::new(SPLASH, 0x5A1A),
            ripples: RippleBuffer::new(),
            splashes: 0,
            hero_wade: Wader {
                wet: false,
                timer: 0.0,
            },
            walker: None,
            patrol: (Vec3::ZERO, Vec3::ZERO),
            patrol_t: 0.0,
            walker_wade: Wader {
                wet: false,
                timer: 0.0,
            },
            warp: None,
            pushable: None,
            crate_home: Vec3::ZERO,
            crate_state: CrateState::Resting,
            crate_wade: Wader {
                wet: false,
                timer: 0.0,
            },
            splash_sounds: (0, Vec3::ZERO),
            ambience: Ambience::new(),
            picked: (0, Vec3::ZERO),
            look: panel::Look::DEFAULT,
            frame_dt: 0.0,
            dt_since_render: 0.0,
            scene_camera: Camera3 {
                eye: Vec3::ZERO,
                target: Vec3::ZERO,
                fov_y: 1.0,
                ..Camera3::DEFAULT
            },
            scene_yaw: 0.0,
            n64: cfg!(target_os = "none"),
            robot_graph: GraphBlob::from_id(trino_core::BlobId::from_path("anim/robot")),
            robots: [None; ROBOTS],
            controller: None,
            last_step: None,
            meshes: [None; MAX_MESHES],
            #[cfg(not(any(target_os = "none", target_os = "horizon", target_family = "wasm")))]
            follow: play::Follow::NEW,
        }
    }

    /// [`Self::blank`] written field by field into `p`: no whole game is
    /// ever built on the stack or kept as a template. The N64 used to copy
    /// a `static` blank (44 KB of RDRAM for the whole run) into its box;
    /// this gives that memory back (issue #66: the base N64 self-test's
    /// heap).
    ///
    /// # Safety
    /// `p` must be valid for writes and aligned for `ShowcaseGame`; every
    /// field is initialized afterwards.
    #[inline(never)]
    pub unsafe fn write_blank(p: *mut Self) {
        // SAFETY: the caller's contract; each write initializes one field.
        unsafe {
            EntityStore::write_new(core::ptr::addr_of_mut!((*p).world));
            core::ptr::addr_of_mut!((*p).hero).write(None);
            core::ptr::addr_of_mut!((*p).pos).write(Vec3::ZERO);
            core::ptr::addr_of_mut!((*p).vel).write(Vec3::ZERO);
            core::ptr::addr_of_mut!((*p).on_ground).write(false);
            core::ptr::addr_of_mut!((*p).coins).write(0);
            core::ptr::addr_of_mut!((*p).total_coins).write(0);
            core::ptr::addr_of_mut!((*p).reached_goal).write(false);
            core::ptr::addr_of_mut!((*p).facing).write(0.0);
            core::ptr::addr_of_mut!((*p).time).write(0.0);
            core::ptr::addr_of_mut!((*p).yaw).write(0.0);
            core::ptr::addr_of_mut!((*p).pitch).write(0.0);
            core::ptr::addr_of_mut!((*p).dist).write(0.0);
            core::ptr::addr_of_mut!((*p).prev).write(InputState::IDLE);
            core::ptr::addr_of_mut!((*p).screen).write(Vec2::ZERO);
            core::ptr::addr_of_mut!((*p).spawn).write(Vec3::ZERO);
            core::ptr::addr_of_mut!((*p).camera_fov).write(1.0);
            core::ptr::addr_of_mut!((*p).light).write(trino_core::DEFAULT_LIGHT);
            core::ptr::addr_of_mut!((*p).clear).write(Color::BLACK);
            core::ptr::addr_of_mut!((*p).ao).write(None);
            core::ptr::addr_of_mut!((*p).linear_light).write(None);
            core::ptr::addr_of_mut!((*p).linear_blend).write(None);
            core::ptr::addr_of_mut!((*p).stereo).write(None);
            core::ptr::addr_of_mut!((*p).post).write(None);
            core::ptr::addr_of_mut!((*p).shadows).write(None);
            core::ptr::addr_of_mut!((*p).receivers)
                .write([ShadowPlane::ground(0.0); MAX_RECEIVERS]);
            core::ptr::addr_of_mut!((*p).n_receivers).write(0);
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            core::ptr::addr_of_mut!((*p).lamps).write(Lamps::NONE);
            core::ptr::addr_of_mut!((*p).sparks).write(ParticleSystem::new(SPARKS, 0x5EED));
            core::ptr::addr_of_mut!((*p).splash).write(ParticleSystem::new(SPLASH, 0x5A1A));
            core::ptr::addr_of_mut!((*p).ripples).write(RippleBuffer::new());
            core::ptr::addr_of_mut!((*p).splashes).write(0);
            core::ptr::addr_of_mut!((*p).hero_wade).write(Wader {
                wet: false,
                timer: 0.0,
            });
            core::ptr::addr_of_mut!((*p).walker).write(None);
            core::ptr::addr_of_mut!((*p).patrol).write((Vec3::ZERO, Vec3::ZERO));
            core::ptr::addr_of_mut!((*p).patrol_t).write(0.0);
            core::ptr::addr_of_mut!((*p).walker_wade).write(Wader {
                wet: false,
                timer: 0.0,
            });
            core::ptr::addr_of_mut!((*p).warp).write(None);
            core::ptr::addr_of_mut!((*p).pushable).write(None);
            core::ptr::addr_of_mut!((*p).crate_home).write(Vec3::ZERO);
            core::ptr::addr_of_mut!((*p).crate_state).write(CrateState::Resting);
            core::ptr::addr_of_mut!((*p).crate_wade).write(Wader {
                wet: false,
                timer: 0.0,
            });
            core::ptr::addr_of_mut!((*p).splash_sounds).write((0, Vec3::ZERO));
            core::ptr::addr_of_mut!((*p).ambience).write(Ambience::new());
            core::ptr::addr_of_mut!((*p).picked).write((0, Vec3::ZERO));
            core::ptr::addr_of_mut!((*p).look).write(panel::Look::DEFAULT);
            core::ptr::addr_of_mut!((*p).frame_dt).write(0.0);
            core::ptr::addr_of_mut!((*p).dt_since_render).write(0.0);
            core::ptr::addr_of_mut!((*p).scene_camera).write(Camera3 {
                eye: Vec3::ZERO,
                target: Vec3::ZERO,
                fov_y: 1.0,
                ..Camera3::DEFAULT
            });
            core::ptr::addr_of_mut!((*p).scene_yaw).write(0.0);
            core::ptr::addr_of_mut!((*p).n64).write(cfg!(target_os = "none"));
            core::ptr::addr_of_mut!((*p).robot_graph).write(GraphBlob::from_id(
                trino_core::BlobId::from_path("anim/robot"),
            ));
            core::ptr::addr_of_mut!((*p).robots).write([None; ROBOTS]);
            core::ptr::addr_of_mut!((*p).controller).write(None);
            core::ptr::addr_of_mut!((*p).last_step).write(None);
            core::ptr::addr_of_mut!((*p).meshes).write([None; MAX_MESHES]);
            #[cfg(not(any(target_os = "none", target_os = "horizon", target_family = "wasm")))]
            core::ptr::addr_of_mut!((*p).follow).write(play::Follow::NEW);
        }
    }

    /// Start over in the exported scene, in place (consoles keep one game
    /// in a box and reset it: a second ~25 KB value on the N64's 64 KB stack
    /// overflowed it).
    pub fn reset(&mut self, screen: Vec2) {
        self.reset_from_scene(
            self.nodes().iter().copied(),
            self.props(),
            scene::CAMERA,
            scene::LIGHT,
            scene::CLEAR,
            screen,
        );
        self.ao = scene::AO;
        self.linear_light = scene::LINEAR_LIGHT;
        self.linear_blend = scene::LINEAR_BLEND;
        self.stereo = scene::STEREO;
        self.post = scene::POST;
        self.set_shadows(scene::SHADOWS, scene::RECEIVERS.iter().copied());
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        self.set_lights(scene::LIGHTS);
    }

    /// [`Self::from_scene`] into this game, in place: every field is set
    /// (the pattern below names them all), the entity store refilled.
    pub fn reset_from_scene(
        &mut self,
        nodes: impl IntoIterator<Item = SceneNode>,
        props: PropsSection<'static>,
        camera: Camera3,
        light: Light,
        clear: Color,
        screen: Vec2,
    ) {
        // Start from the scene's own camera, expressed as an orbit.
        let d = camera.eye - camera.target;
        let dist = sqrt(d.dot(d).max(1e-6));
        let ShowcaseGame {
            world,
            hero,
            pos,
            vel,
            on_ground,
            coins,
            total_coins,
            reached_goal,
            facing,
            time,
            yaw,
            pitch,
            dist: orbit,
            prev,
            screen: scr,
            spawn,
            camera_fov,
            light: lgt,
            clear: clr,
            ao,
            linear_light,
            linear_blend,
            stereo,
            post,
            shadows,
            receivers: _,
            n_receivers,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            lamps,
            sparks,
            splash,
            ripples,
            splashes,
            hero_wade,
            walker,
            patrol,
            patrol_t,
            walker_wade,
            warp,
            pushable,
            crate_home,
            crate_state,
            crate_wade,
            splash_sounds,
            ambience,
            picked,
            look,
            frame_dt,
            dt_since_render,
            scene_camera,
            scene_yaw,
            // Which scene the game plays: kept by a reset.
            n64: _,
            // The blob cache stays; the instances start at the next update.
            robot_graph: _,
            robots,
            controller,
            last_step,
            meshes,
            // Asked once in a run, whatever scene is played.
            #[cfg(not(any(target_os = "none", target_os = "horizon", target_family = "wasm")))]
                follow: _,
        } = self;
        *robots = [None; ROBOTS];
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            *lamps = Lamps::NONE;
        }
        // snippet: spawn-scene
        world.clear();
        // The first `character` body (issue #66) is the hero's controller.
        let mut body = None;
        for n in nodes {
            if body.is_none()
                && let Some(c) = n.character
            {
                body = Some((c, n.position()));
            }
            if world.spawn(trino_core::Entity::from_node(&n)).is_none() {
                break;
            }
        }
        let body_at = body.map(|(_, at)| at);
        *controller = body.map(|(c, at)| {
            let cfg = c.config(GRAVITY, MAX_FALL);
            CharacterController::new(cfg, V3::new(at.x, at.y + cfg.half.y, at.z))
        });
        *last_step = None;
        *meshes = [None; MAX_MESHES];
        *hero = world.with_tag("player").next();
        // snippet: end
        *spawn = body_at.unwrap_or_else(|| {
            world
                .find("spawn")
                .and_then(|id| world.get(id))
                .map_or(Vec3::ZERO, |e| e.position())
        });
        *pos = match controller {
            Some(c) => c.pos.into(),
            None => *spawn + Vec3::new(0.0, HERO_HALF.y, 0.0),
        };
        *vel = Vec3::ZERO;
        *on_ground = false;
        *coins = 0;
        *total_coins = world.with_tag("coin").count() as u32;
        *reached_goal = false;
        *facing = 0.0;
        *time = 0.0;
        *yaw = atan2(d.x, -d.z);
        *pitch = (d.y / dist).clamp(0.15, 1.2);
        *orbit = dist * 0.7;
        *prev = InputState::default();
        *scr = screen;
        *camera_fov = camera.fov_y;
        *lgt = light;
        *clr = clear;
        *ao = None;
        *linear_light = None;
        *linear_blend = None;
        *stereo = None;
        *post = None;
        *shadows = None;
        *n_receivers = 0;
        *sparks = ParticleSystem::new(SPARKS, 0x5EED);
        *splash = ParticleSystem::new(SPLASH, 0x5A1A);
        ripples.clear();
        *splashes = 0;
        *hero_wade = Wader::default();
        *walker = world.with_tag("patrol").next();
        let end = world
            .with_tag("patrol-end")
            .next()
            .and_then(|id| world.get(id))
            .map(|e| e.position());
        match (walker.and_then(|id| world.get(id)), end) {
            (Some(w), Some(end)) => *patrol = (w.position(), end),
            _ => {
                *walker = None;
                *patrol = (Vec3::ZERO, Vec3::ZERO);
            }
        }
        *patrol_t = 0.0;
        *walker_wade = Wader::default();
        // The warp pad's authored fields (issue #174): a node's props are
        // found by its index, and the entity its `to` points at by the
        // same index (the scene was just spawned in order).
        *warp = None;
        for p in props.iter().filter(|p| p.kind() == "warp") {
            let at = |node: usize| world.iter().nth(node).map(|(id, e)| (id, e.position()));
            if let (Some((trigger, _)), Some((_, to))) =
                (at(p.node()), p.get_ref("to").and_then(at))
            {
                *warp = Some(Warp {
                    trigger,
                    to,
                    lift: p.get_f32("lift").unwrap_or(0.0),
                    keep_speed: p.get_bool("keep_speed").unwrap_or(false),
                });
            }
        }
        *pushable = world.with_tag("pushable").next();
        *crate_home = pushable
            .and_then(|id| world.get(id))
            .map_or(Vec3::ZERO, |e| e.position());
        *crate_state = CrateState::Resting;
        *crate_wade = Wader::default();
        *splash_sounds = (0, Vec3::ZERO);
        *ambience = Ambience::new();
        *picked = (0, Vec3::ZERO);
        *look = panel::Look::DEFAULT;
        *frame_dt = 1.0 / 60.0;
        *dt_since_render = 0.0;
        *scene_camera = camera;
        *scene_yaw = atan2(d.x, -d.z);
    }

    /// The camera of the current preset ([`panel::Look::camera`]): the
    /// orbit behind the hero, a steep one, or the scene's own camera.
    /// The seconds played, which water, clips and plants move by.
    pub fn time(&self) -> f32 {
        self.time
    }

    /// The picture the game lays out for.
    pub fn screen(&self) -> Vec2 {
        self.screen
    }

    pub fn camera(&self) -> Camera3 {
        let (pitch, dist) = match self.look.camera {
            panel::CAMERA_SCENE => return self.scene_camera,
            panel::CAMERA_HIGH => (1.1, self.dist * 1.5),
            _ => (self.pitch, self.dist),
        };
        let cp = cos(pitch);
        let target = self.pos + Vec3::new(0.0, 0.6, 0.0);
        Camera3 {
            eye: target + Vec3::new(cp * sin(self.yaw), sin(pitch), -cp * cos(self.yaw)) * dist,
            target,
            fov_y: self.camera_fov,
            ..Camera3::DEFAULT
        }
    }

    /// Draw one entity seen from `eye` (its LOD, its clip at the game's
    /// clock; coins spin and bob).
    fn draw_entity(&self, r: &mut dyn Renderer, id: EntityId, e: &trino_core::Entity, eye: Vec3) {
        // LOD from the scene: far trees swap to cheaper fake objects.
        let Some(model) = e.model_from(eye).filter(|_| e.visible) else {
            return;
        };
        // A copy of the surface only for a clip's pose: every entity's copy
        // was a hundred bytes per draw on the N64.
        let posed;
        // snippet: graph-pose
        let graph = self.robot_graph.graph();
        let robot = self
            .robots
            .iter()
            .flatten()
            .find(|(r, _)| *r == id)
            .zip(graph)
            .map(|((_, inst), g)| inst.anim(&g));
        // snippet: end
        let params = match (robot, e.anim) {
            (Some(a), _) => {
                posed = ModelParams {
                    anim: Some(a),
                    ..e.params
                };
                &posed
            }
            (None, Some((clip, speed))) => {
                posed = ModelParams {
                    anim: Some(trino_core::AnimRef::new(clip, self.time * speed)),
                    ..e.params
                };
                &posed
            }
            (None, None) => &e.params,
        };
        let m = if e.has_tag("coin") {
            let p = e.position();
            let spin = Mat34::from_rotation_scale_translation(
                Vec3::new(0.0, self.time * 2.0, 0.0),
                Vec3::ONE,
                p + Vec3::new(0.0, sin(self.time * 3.0 + p.x) * 0.12, 0.0),
            );
            let back = Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, -p);
            spin.mul(&back).mul(&e.matrix)
        } else {
            e.matrix
        };
        r.draw_model_matrix(model, &m, Material::VertexLit, params);
    }

    /// The yaw walking is relative to: the orbit's, or the scene camera's.
    fn walk_yaw(&self) -> f32 {
        if self.look.camera == panel::CAMERA_SCENE {
            self.scene_yaw
        } else {
            self.yaw
        }
    }

    /// Smoothed time between drawn frames in seconds (the panel's readout).
    pub fn frame_dt(&self) -> f32 {
        self.frame_dt
    }

    /// Last frame's input (the panel lights a held button).
    pub fn prev_input(&self) -> &InputState {
        &self.prev
    }

    /// Coins still in the world (tag `coin`).
    pub fn coins_left(&self) -> usize {
        self.world.with_tag("coin").count()
    }

    /// The hero's half extents: the controller's body, or the showcase's.
    fn hero_half(&self) -> Vec3 {
        self.controller.map_or(HERO_HALF, |c| c.cfg.half.into())
    }

    /// Walk the hero with the engine's controller and this body even
    /// without a `character` in the scene (the editor's "Simulate
    /// controller"); the hero keeps its place.
    pub fn use_controller(&mut self, c: trino_core::physics::Character) {
        if self.controller.is_some() {
            return;
        }
        let cfg = c.config(GRAVITY, MAX_FALL);
        let feet = self.pos - Vec3::new(0.0, HERO_HALF.y, 0.0);
        self.controller = Some(CharacterController::new(
            cfg,
            V3::new(feet.x, feet.y + cfg.half.y, feet.z),
        ));
        self.pos = Vec3::new(feet.x, feet.y + cfg.half.y, feet.z);
    }

    /// Put the hero's feet at `feet`, at rest (tests, the editor's tools).
    pub fn teleport_hero(&mut self, feet: Vec3) {
        let half = self.hero_half();
        let c = Vec3::new(feet.x, feet.y + half.y, feet.z);
        if let Some(ctl) = self.controller.as_mut() {
            ctl.teleport(c.into());
        }
        self.pos = c;
        self.vel = Vec3::ZERO;
    }

    /// The controller and its last step (the editor's debug overlay).
    pub fn controller_debug(&self) -> Option<(CharacterController<f32>, StepReport<f32>)> {
        Some((self.controller?, self.last_step?))
    }

    /// Give the mesh colliders whose blob is `id` (`collision/<model>`)
    /// their triangles. Returns how many entities use it.
    pub fn attach_mesh(&mut self, id: u32, blob: &'static [u8]) -> usize {
        if MeshCollider::parse(blob).is_err() {
            return 0;
        }
        let mut n = 0;
        for (eid, e) in self.world.iter() {
            let Some(c) = e.collider.filter(|c| !c.trigger) else {
                continue;
            };
            if let Shape::Mesh { mesh: m, .. } = c.shape
                && m == id
                && let Some(slot) = self.meshes.iter_mut().find(|s| s.is_none())
            {
                *slot = Some((id, blob, eid));
                n += 1;
            }
        }
        n
    }

    /// The mesh colliders the scene names but no host attached yet.
    fn missing_meshes(&self) -> impl Iterator<Item = u32> + '_ {
        self.world
            .iter()
            .filter_map(|(_, e)| match e.collider?.shape {
                Shape::Mesh { mesh, .. }
                    if !self.meshes.iter().flatten().any(|(m, _, _)| *m == mesh) =>
                {
                    Some(mesh)
                }
                _ => None,
            })
    }

    /// The hero on the engine's controller: walk, jump, step.
    fn controller_physics(
        &mut self,
        mut ctl: CharacterController<f32>,
        wish: Vec3,
        jump: bool,
        dt: f32,
    ) {
        let mut solids = [Solid::new(Aabb::EMPTY, 0); CAPACITY];
        let n = self.world.level_solids(&mut solids, None);
        let mut surfaces = [Surface::solid(Box3::new(V3::ZERO, V3::ZERO)); CAPACITY];
        for (s, out) in solids[..n].iter().zip(surfaces.iter_mut()) {
            *out = s.into();
        }
        ctl.vel.x = wish.x * SPEED;
        ctl.vel.z = wish.z * SPEED;
        ctl.jump(jump, JUMP);
        // The mesh colliders, placed where their entities are now.
        let mut placed: [Option<MeshInstance<'static>>; MAX_MESHES] = [None; MAX_MESHES];
        for (out, slot) in placed.iter_mut().zip(&self.meshes) {
            *out = slot.and_then(|(_, blob, eid)| {
                let e = self.world.get(eid)?;
                let layer = e.collider.map_or(1, |c| c.layer);
                Some(MeshInstance::new(MeshCollider::parse(blob).ok()?, e.matrix).on_layer(layer))
            });
        }
        let mut refs: [&dyn trino_core::physics::MeshQuery<f32>; MAX_MESHES] =
            [&NO_MESH; MAX_MESHES];
        let mut n_meshes = 0;
        for m in placed.iter().flatten() {
            refs[n_meshes] = m;
            n_meshes += 1;
        }
        let rep = ctl.step(dt, &surfaces[..n], &refs[..n_meshes]);
        if ctl.pos.y < -10.0 {
            let half = ctl.cfg.half.y;
            ctl.teleport(V3::new(self.spawn.x, self.spawn.y + half, self.spawn.z));
        }
        self.pos = ctl.pos.into();
        self.vel = ctl.vel.into();
        self.on_ground = ctl.on_ground;
        self.controller = Some(ctl);
        self.last_step = Some(rep);
    }

    fn physics(&mut self, wish: Vec3, jump: bool, dt: f32) {
        if let Some(ctl) = self.controller {
            self.controller_physics(ctl, wish, jump, dt);
            return;
        }
        let mut solids = [Aabb::EMPTY; CAPACITY];
        let mut ids = [EntityId::NONE; CAPACITY];
        let n = self.world.solids(&mut solids, Some(&mut ids));
        let feet = self.pos - Vec3::new(0.0, HERO_HALF.y, 0.0);
        let speed = if river::wading_depth(feet) > 0.15 {
            SPEED * WADE_SPEED
        } else {
            SPEED
        };
        self.vel.x = wish.x * speed;
        self.vel.z = wish.z * speed;
        if jump && self.on_ground {
            self.vel.y = JUMP;
        }
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(STEP);
            left -= h;
            self.vel.y -= GRAVITY * h;
            let want = self.vel;
            let out = move_aabb(self.pos, HERO_HALF, self.vel, h, &solids[..n]);
            if out.hit_wall {
                self.push_crate(&mut solids[..n], &ids[..n], want, h);
            }
            self.pos = out.pos;
            self.vel = out.vel;
            self.on_ground = out.on_ground;
            // The ground: the carved terrain, the stepping stones, the
            // bridge (`river::floor_height`; no collider models it).
            let floor = river::floor_height(self.pos.x, self.pos.z) + HERO_HALF.y;
            if self.pos.y <= floor {
                self.pos.y = floor;
                if self.vel.y < 0.0 {
                    self.vel.y = 0.0;
                }
                self.on_ground = true;
            }
        }
        // Fell off the world: back to the spawn.
        if self.pos.y < -10.0 {
            self.pos = self.spawn + Vec3::new(0.0, HERO_HALF.y, 0.0);
            self.vel = Vec3::ZERO;
        }
    }

    /// The hero walked into the loose crate: shove it along (it stops at
    /// other solids), at the hero's pace.
    fn push_crate(&mut self, solids: &mut [Aabb], ids: &[EntityId], vel: Vec3, h: f32) {
        let Some(id) = self
            .pushable
            .filter(|_| self.crate_state == CrateState::Resting)
        else {
            return;
        };
        let Some(i) = ids.iter().position(|&x| x == id) else {
            return;
        };
        // Touching it, in the direction of the push.
        let reach = Aabb::from_center_half(
            self.pos + Vec3::new(vel.x, 0.0, vel.z) * (h * 2.0),
            HERO_HALF + Vec3::new(0.05, -0.05, 0.05),
        );
        if !reach.overlaps(&solids[i]) {
            return;
        }
        let d = Vec3::new(vel.x, 0.0, vel.z) * h;
        let moved = Aabb::new(solids[i].min + d, solids[i].max + d);
        let blocked = solids
            .iter()
            .enumerate()
            .any(|(j, s)| j != i && moved.overlaps(s));
        if blocked {
            return;
        }
        solids[i] = moved;
        if let Some(e) = self.world.get_mut(id) {
            e.translate(d);
        }
    }

    /// Something entered the water or waded: a ripple, and for an entry
    /// droplets and a splash sound.
    fn contact(&mut self, c: Contact) {
        match c {
            Contact::Splash(at, hard) => {
                self.ripples
                    .spawn(Vec2::new(at.x, at.z), RIPPLE_ENTER * (0.6 + hard));
                self.splash.origin = at;
                self.splash.burst((6.0 + 10.0 * hard) as usize);
                self.splashes += 1;
                self.splash_sounds = (self.splash_sounds.0 + 1, at);
            }
            Contact::Wade(at) => self.ripples.spawn(Vec2::new(at.x, at.z), RIPPLE_WADE),
        }
    }

    /// Give every robot that plays a clip at speed 1 a graph instance, in
    /// the state named like its clip (`walk`, `wave`); the walker is moving.
    fn start_robots(&mut self, graph: &AnimGraph) {
        let robot = trino_core::ModelId(trino_core::asset_id("models/robot"));
        let moving = graph.param_named("moving");
        let mut n = 0;
        for (id, e) in self.world.iter() {
            let Some((clip, speed)) = e.anim else {
                continue;
            };
            if e.model != Some(robot) || speed != 1.0 || n == ROBOTS {
                continue;
            }
            let Some(state) = graph.state_index(StateId(clip.0)) else {
                continue;
            };
            // snippet: graph-start
            let mut inst = AnimGraphInstance::new_in(graph, state);
            if let Some(m) = moving {
                inst.set_bool(m, Some(id) == self.walker);
            }
            self.robots[n] = Some((id, inst));
            // snippet: end
            n += 1;
        }
    }

    /// The robots' graph instances (tests read them).
    pub fn robot_instances(&self) -> impl Iterator<Item = &(EntityId, AnimGraphInstance)> {
        self.robots.iter().flatten()
    }

    /// The patrolling robot walks to the far bank and back, through the
    /// ford: it wades, and the river ripples around it.
    fn patrol(&mut self, dt: f32) {
        let Some(id) = self.walker else {
            return;
        };
        let (a, b) = self.patrol;
        let d = b - a;
        let len = sqrt(d.x * d.x + d.z * d.z).max(1e-3);
        // A ping-pong over 0..2 (out and back).
        self.patrol_t = (self.patrol_t + dt * PATROL_SPEED / len) % 2.0;
        let (k, dir) = if self.patrol_t < 1.0 {
            (self.patrol_t, 1.0)
        } else {
            (2.0 - self.patrol_t, -1.0)
        };
        let x = a.x + d.x * k;
        let z = a.z + d.z * k;
        let feet = Vec3::new(x, river::terrain_height(x, z), z);
        let yaw = atan2(d.x * dir, d.z * dir);
        if let Some(e) = self.world.get_mut(id) {
            e.matrix =
                Mat34::from_rotation_scale_translation(Vec3::new(0.0, yaw, 0.0), Vec3::ONE, feet);
        }
        if let Some(c) = self.walker_wade.step(feet, PATROL_SPEED, 0.0, dt) {
            self.contact(c);
        }
    }

    /// The loose crate: falls when shoved off the bank, floats down the
    /// river (no longer solid), and comes back home past the delta.
    fn crate_physics(&mut self, dt: f32) {
        let Some(id) = self.pushable else {
            return;
        };
        let Some(p) = self.world.get(id).map(|e| e.position()) else {
            return;
        };
        let floor = river::terrain_height(p.x, p.z);
        let mut p = p;
        // Deep enough under the surface to float off its bank.
        let floats = |p: Vec3| river::over_water(p.x, p.z) && p.y < river::WATER_Y - 0.2;
        match self.crate_state {
            CrateState::Resting if floats(p) => {
                self.crate_state = CrateState::Falling(0.0);
            }
            CrateState::Resting => {
                if p.y > floor + 0.02 {
                    self.crate_state = CrateState::Falling(0.0);
                }
            }
            CrateState::Falling(vy) => {
                let vy = vy - GRAVITY * dt;
                p.y += vy * dt;
                let float_at = river::WATER_Y - CRATE_HALF * 0.6;
                if floats(p) || (river::over_water(p.x, p.z) && p.y <= float_at) {
                    p.y = float_at;
                    self.crate_state = CrateState::Floating;
                    // No longer an obstacle: it drifts in the water.
                    if let Some(e) = self.world.get_mut(id) {
                        e.collider = None;
                    }
                } else if p.y <= floor {
                    p.y = floor;
                    self.crate_state = CrateState::Resting;
                } else {
                    self.crate_state = CrateState::Falling(vy);
                }
                let feet = Vec3::new(p.x, p.y, p.z);
                if let Some(c) = self.crate_wade.step(feet, 0.0, vy, dt) {
                    self.contact(c);
                }
            }
            CrateState::Floating => match river::locate(p.x, p.z) {
                Some(c) if p.x < 19.0 => {
                    p.x += c.flow.0 * DRIFT_SPEED * dt;
                    p.z += c.flow.1 * DRIFT_SPEED * dt;
                    p.y = river::WATER_Y - CRATE_HALF * 0.6
                        + 0.03 * trino_core::water::sin_turns(self.time * 0.6);
                    if let Some(c) = self.crate_wade.step(p, DRIFT_SPEED, 0.0, dt) {
                        self.contact(c);
                    }
                }
                _ => {
                    // Washed out of the world: back on the bank.
                    p = self.crate_home;
                    self.crate_state = CrateState::Resting;
                    self.crate_wade = Wader::default();
                    if let Some(node) = trino_core::scene::find(self.nodes(), "loose-crate")
                        && let Some(e) = self.world.get_mut(id)
                    {
                        e.collider = node.collider;
                    }
                }
            },
        }
        if let Some(e) = self.world.get_mut(id) {
            e.set_position(p);
        }
    }

    /// Something in the river this frame: where the hero is.
    fn hero_water(&mut self, dt: f32) {
        let feet = self.pos - Vec3::new(0.0, HERO_HALF.y, 0.0);
        let speed = sqrt(self.vel.x * self.vel.x + self.vel.z * self.vel.z);
        if let Some(c) = self.hero_wade.step(feet, speed, self.vel.y, dt) {
            self.contact(c);
        }
    }

    fn pickups(&mut self) {
        let me = Aabb::from_center_half(self.pos, HERO_HALF);
        let mut touched = [None; 8];
        for (slot, id) in touched.iter_mut().zip(self.world.triggers_overlapping(&me)) {
            *slot = Some(id);
        }
        for id in touched.into_iter().flatten() {
            let Some(e) = self.world.get(id) else {
                continue;
            };
            if e.has_tag("coin") {
                self.picked = (self.picked.0 + 1, e.position());
                self.sparks.origin = e.position();
                self.sparks.burst(12);
                self.world.despawn(id);
                self.coins += 1;
            } else if e.has_tag("goal") && self.coins == self.total_coins {
                self.reached_goal = true;
            } else if let Some(w) = self.warp.filter(|w| w.trigger == id) {
                // Put the hero at the pad's authored destination.
                let speed = self.vel;
                self.teleport_hero(w.to + Vec3::new(0.0, w.lift, 0.0));
                if w.keep_speed {
                    self.vel = speed;
                }
            }
        }
    }
}

impl Default for ShowcaseGame {
    fn default() -> Self {
        Self::new()
    }
}

impl Game for ShowcaseGame {
    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        input: &InputState,
        audio: &mut dyn Audio,
        dt: f32,
    ) {
        #[cfg(not(any(target_os = "none", target_os = "horizon", target_family = "wasm")))]
        let Some(dt) = self.follow_editor(platform, dt) else {
            return; // Paused in the editor: the same frame again.
        };
        // Mesh colliders (issue #66) the host has not attached: their
        // `collision/<model>` blobs.
        let mut want = [0u32; MAX_MESHES];
        let mut n = 0;
        for id in self.missing_meshes() {
            if n < want.len() && !want[..n].contains(&id) {
                want[n] = id;
                n += 1;
            }
        }
        for &id in &want[..n] {
            if let Some(blob) = platform.blob(trino_core::BlobId(id)) {
                self.attach_mesh(id, blob);
            }
        }
        let (graph, changed) = self.robot_graph.get(platform);
        if changed {
            self.robots = [None; ROBOTS];
        }
        // Started with the scene's clock, so a state's seconds are `time`.
        if let Some(g) = graph
            && self.time == 0.0
            && self.robots.iter().all(Option::is_none)
        {
            self.start_robots(&g);
        }
        self.update(input, audio, dt);
    }

    fn update(&mut self, input: &InputState, audio: &mut dyn Audio, dt: f32) {
        // Look toggles: a pad button, or a tap on the bottom-screen panel
        // (fresh presses only: held does not repeat).
        let tap = panel::tapped(input, &self.prev);
        for t in panel::TOGGLES {
            if input.just_pressed(&self.prev, t.button()) || tap == Some(t) {
                self.look.apply(t);
            }
        }
        self.dt_since_render += dt;
        if !self.look.paused {
            self.time += dt;
        }
        // snippet: graph-update
        // The robots' graph clocks take the same steps as `time`.
        if let Some(g) = self.robot_graph.graph() {
            let step = if self.look.paused { 0.0 } else { dt };
            for (_, inst) in self.robots.iter_mut().flatten() {
                inst.update(&g, step);
            }
        }
        // snippet: end
        let mut dx = input.stick.x;
        let mut dy = input.stick.y;
        if input.is_down(Button::DpadLeft) {
            dx -= 1.0;
        }
        if input.is_down(Button::DpadRight) {
            dx += 1.0;
        }
        if input.is_down(Button::DpadUp) {
            dy += 1.0;
        }
        if input.is_down(Button::DpadDown) {
            dy -= 1.0;
        }
        if input.is_down(Button::L) {
            self.yaw -= 1.8 * dt;
        }
        if input.is_down(Button::R) {
            self.yaw += 1.8 * dt;
        }
        // Camera-relative walk: "up" moves away from the camera.
        let yaw = self.walk_yaw();
        let fwd = Vec3::new(-sin(yaw), 0.0, cos(yaw));
        let right = Vec3::new(cos(yaw), 0.0, sin(yaw));
        let mut wish = fwd * dy + right * dx;
        let len2 = wish.dot(wish);
        if len2 > 1.0 {
            wish = wish * (1.0 / sqrt(len2));
        }
        if !self.look.paused {
            self.sparks.update(dt);
            self.splash.update(dt);
            self.ripples.update(dt);
            self.patrol(dt);
            self.crate_physics(dt);
        }
        let jump = input.just_pressed(&self.prev, Button::A);
        self.prev = *input;
        if !self.reached_goal {
            self.physics(wish, jump, dt);
            self.hero_water(dt);
            let before = self.coins;
            self.pickups();
            // Positional audio: the pickup is heard from where it happened,
            // the last coin plays the fanfare over the music.
            let (n, at) = core::mem::replace(&mut self.picked, (0, Vec3::ZERO));
            if n > 0 {
                let listener = Listener::from_camera(&self.camera());
                let params = spatialize(&listener, at, 25.0, 1.0);
                for _ in 0..n {
                    audio.play_sound_with(COIN_SOUND, &params);
                }
                if before < self.total_coins && self.coins == self.total_coins {
                    audio.play_stinger(FANFARE);
                }
            }
        }
        // Splashes, heard from where they happened.
        let (n, at) = core::mem::replace(&mut self.splash_sounds, (0, Vec3::ZERO));
        if n > 0 {
            let listener = Listener::from_camera(&self.camera());
            audio.play_sound_with(SPLASH_SOUND, &spatialize(&listener, at, 22.0, 0.9));
        }
        // Scene sound sources (looping voices steered by distance and side).
        let listener = Listener::from_camera(&self.camera());
        self.ambience
            .update(audio, &listener, self.world.sound_sources());
        let half = self.hero_half();
        if let Some(hero) = self.hero.and_then(|h| self.world.get_mut(h)) {
            let feet = self.pos - Vec3::new(0.0, half.y, 0.0);
            // Face the walk direction.
            if len2 > 0.01 {
                self.facing = atan2(wish.x, wish.z);
            }
            hero.matrix = Mat34::from_rotation_scale_translation(
                Vec3::new(0.0, self.facing, 0.0),
                Vec3::ONE,
                feet,
            );
        }
    }

    /// The hero, the coins, the clock, the robot's patrol, the crate and
    /// the edges' last buttons (issue #67: the editor's Play here records
    /// and replays scenes).
    fn state_hash(&self) -> Option<u64> {
        let mut h = trino_core::StateHasher::new();
        h.vec3(self.pos).vec3(self.vel).bool(self.on_ground);
        h.u32(self.coins).bool(self.reached_goal);
        h.f32(self.facing).f32(self.time).f32(self.yaw);
        h.u32(self.prev.button_bits());
        h.f32(self.patrol_t).u32(self.splashes);
        match self.crate_state {
            CrateState::Resting => h.u8(0),
            CrateState::Falling(v) => h.u8(1).f32(v),
            CrateState::Floating => h.u8(2),
        };
        if let Some(c) = self.pushable.and_then(|id| self.world.get(id)) {
            h.f32(c.matrix.m[0][3])
                .f32(c.matrix.m[1][3])
                .f32(c.matrix.m[2][3]);
        }
        Some(h.value())
    }

    /// The whole game, byte for byte: the editor's replay scrubber keeps a
    /// snapshot every few seconds to seek from.
    fn state_size(&self) -> usize {
        trino_core::snapshot::size_of_raw::<ShowcaseGame>()
    }

    fn save_state(&self, out: &mut [u8]) -> Option<usize> {
        // SAFETY: plain data (no_std, no alloc): values, arrays, `'static`
        // borrows of baked blobs.
        unsafe { trino_core::snapshot::save_raw(self, out) }
    }

    fn load_state(&mut self, bytes: &[u8]) -> bool {
        // SAFETY: as `save_state`; the snapshot is this process's own.
        unsafe { trino_core::snapshot::load_raw(self, bytes) }
    }

    fn render(&mut self, r: &mut dyn Renderer) {
        self.render_with(r, &mut |_| {});
    }
}

impl ShowcaseGame {
    /// [`Game::render`], with what `more` draws in the world: after the scene
    /// and before the text on it. (The editor's Play here has the scene's
    /// particle effects there, whose blobs this game does not read.)
    pub fn render_with(&mut self, r: &mut dyn Renderer, more: &mut dyn FnMut(&mut dyn Renderer)) {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        let dt = self.dt_since_render;
        if self.dt_since_render > 0.0 {
            self.frame_dt += (self.dt_since_render - self.frame_dt) * 0.125;
            self.dt_since_render = 0.0;
        }
        let camera = self.camera();
        r.begin_frame(self.clear);
        // Stereo first, before any top-screen draw (cleared every frame).
        r.set_stereo(self.stereo.as_ref());
        r.set_camera(&camera);
        // The scene's light as authored unless the panel switched it; the
        // filter every frame (it persists in the renderer: `Default` hands
        // the next game the target's own default).
        r.set_light(&self.look.light(&self.light));
        r.set_texture_filter(self.look.filter);
        // The scene's screen-space AO (PC native; cleared every frame).
        r.set_ambient_occlusion(self.ao.as_ref());
        r.set_linear_light(self.linear_light.as_ref());
        r.set_linear_blend(self.linear_blend.as_ref());
        r.set_post(self.post.as_ref());
        // The scene's shadows and receivers (cleared every frame).
        r.set_shadows(self.shadows.as_ref());
        r.set_shadow_receivers(&self.receivers[..self.n_receivers as usize]);
        // The scene's lamps, where their entities are.
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            let view = trino_core::LightView::new(&camera, self.screen).measured_from(self.pos);
            let lamps = self.world.light_sources(self.lamps.lights, u64::MAX);
            self.lamps.picker.pick(&view, r.caps(), dt, lamps);
            self.lamps.picker.apply(r);
        }
        // The river's clock and ripples (cleared every frame, like AO).
        r.set_water(self.time, self.ripples.as_slice());
        // Everything the editor placed (animated clips included), coins
        // spinning and bobbing on top — game logic driven by tags. Water
        // last: it is translucent, so what lies under it must be drawn.
        for water in [false, true] {
            for (id, e) in self.world.iter() {
                if e.has_tag("water") == water {
                    self.draw_entity(r, id, e, camera.eye);
                }
            }
        }
        // The plants of the baked scene the editor plays (issue #374): the
        // exported code of the game's own has none.
        #[cfg(not(any(target_os = "none", target_os = "horizon", target_family = "wasm")))]
        if let Some((scene, blobs)) = &self.follow.plants {
            let view = trino_core::foliage::FoliageView::new(camera.eye);
            r.set_wind(self.time, scene.wind().as_ref());
            scene.draw_plants(r, &view, u64::MAX, |id| {
                let found = blobs.iter().flatten().find(|(b, _)| *b == id);
                found.map(|(_, bytes)| *bytes)
            });
        }
        self.sparks.draw(r);
        self.splash.draw(r);
        more(r);
        let mut hud = TextBuf::<24>::new();
        let _ = write!(hud, "COINS {}/{}", self.coins, self.total_coins);
        r.draw_text(
            FONT,
            Vec2::new(8.0, 8.0),
            hud.as_str(),
            &TextParams::DEFAULT,
        );
        if self.reached_goal {
            r.draw_text(
                FONT,
                Vec2::new(self.screen.x * 0.5, self.screen.y * 0.5 - 10.0),
                "YOU WIN!",
                &TextParams {
                    scale: 2.0,
                    tint: Color::rgb(255, 230, 90),
                    align: TextAlign::Center,
                },
            );
        } else if self.coins == self.total_coins {
            r.draw_text(
                FONT,
                Vec2::new(self.screen.x * 0.5, 8.0),
                "GO TO THE GOAL",
                &TextParams {
                    align: TextAlign::Center,
                    ..TextParams::DEFAULT
                },
            );
        }
        // ---- Bottom screen (3DS touch screen / PC 3DS profile) ----
        // Single-screen targets refuse it: nothing more is drawn there.
        if r.on_screen(Screen::Bottom) {
            panel::draw(self, r);
        }
        r.end_frame();
    }
}

/// The river's performance scene (`showcase-river`): the same game state
/// on every target, measured like castle64's scenes (`castle64::perf`) —
/// its T&L work pinned on the PC (`xtask/tests/perf_budget.rs`), its time
/// in ares (`cargo xtask test n64`).
pub mod perf {
    use super::{ShowcaseGame, river};
    use trino_core::{Audio, EntityId, Game, InputState, Renderer, Vec2, Vec3};

    pub const NAME: &str = "showcase-river";
    /// Frames measured (each one idle update + render).
    pub const MEASURE_FRAMES: u32 = 4;
    /// Frames drawn before the measured ones, neither timed nor counted: a
    /// running game has drawn the scene before, so a backend's caches of
    /// its draws (the N64's draw and water memos) hold them.
    pub const WARM_FRAMES: u32 = 1;
    pub const DT: f32 = 1.0 / 60.0;

    /// Reset `game` into the scene: the scene's own camera, the hero walked
    /// into the middle of the river (a splash, wading ripples), the robot
    /// on its patrol. Callers then run `MEASURE_FRAMES` idle frames.
    pub fn river_scene(game: &mut ShowcaseGame, screen: Vec2, audio: &mut dyn Audio) {
        game.reset(screen);
        game.look.camera = super::panel::CAMERA_SCENE;
        let c = river::COURSE[8];
        game.pos = Vec3::new(c.x, 0.6, c.z - 2.4);
        let mut walk = InputState::default();
        // Scene camera: "up" walks along its view, toward the river.
        walk.stick = Vec2::new(0.0, 1.0);
        for _ in 0..40 {
            game.update(&walk, audio, DT);
        }
    }

    /// The river alone (`micro-river`, issue #69): the scene camera, the
    /// game's light and water material, two ripples, nothing else drawn —
    /// so the river's own cost is read directly instead of subtracted from
    /// [`NAME`]. Gated like the castle64 scenes (both baselines).
    pub const MICRO_RIVER: &str = "micro-river";

    /// Reset `game` for [`MICRO_RIVER`]: the scene camera, a fixed clock,
    /// one fresh ripple near the ford and one older ring downstream.
    pub fn micro_river_scene(game: &mut ShowcaseGame, screen: Vec2) {
        game.reset(screen);
        game.look.camera = super::panel::CAMERA_SCENE;
        game.time = 2.0;
        game.ripples.clear();
        let (a, b) = (river::COURSE[8], river::COURSE[6]);
        game.ripples.spawn(Vec2::new(b.x, b.z), super::RIPPLE_ENTER);
        game.ripples.update(0.9);
        game.ripples
            .spawn(Vec2::new(a.x, a.z + 0.4), super::RIPPLE_ENTER);
    }

    /// One [`MICRO_RIVER`] frame: the water's clock and ripples advance by
    /// [`DT`] (the "update"), and only the `water` entities are drawn.
    pub fn micro_river_update(game: &mut ShowcaseGame) {
        game.time += DT;
        game.ripples.update(DT);
    }

    /// The water entities [`MICRO_RIVER`] draws (the river's pieces), found
    /// once: the frame measures the river, not a walk over every entity.
    pub fn micro_river_ids(game: &ShowcaseGame) -> ([EntityId; 16], usize) {
        let mut ids = [EntityId::NONE; 16];
        let mut n = 0;
        for (id, e) in game.world.iter() {
            if e.has_tag("water") && n < ids.len() {
                ids[n] = id;
                n += 1;
            }
        }
        (ids, n)
    }

    /// Draw [`MICRO_RIVER`]'s frame: what [`ShowcaseGame::render`] sets up
    /// (camera, light, filter, water state), then the water entities `ids`
    /// ([`micro_river_ids`]).
    pub fn micro_river_render(game: &ShowcaseGame, ids: &[EntityId], r: &mut dyn Renderer) {
        let camera = game.camera();
        r.begin_frame(game.clear);
        r.set_camera(&camera);
        r.set_light(&game.look.light(&game.light));
        r.set_texture_filter(game.look.filter);
        r.set_water(game.time, game.ripples.as_slice());
        for (&id, e) in ids.iter().filter_map(|id| Some((id, game.world.get(*id)?))) {
            game.draw_entity(r, id, e, camera.eye);
        }
        r.end_frame();
    }
}

/// A scripted playthrough for console self-tests and PC tests: walks the
/// hero from the spawn through every coin to the goal, driving the real
/// `update` with steering input. Returns the frames it took, or `Err`
/// with the step that never completed.
pub fn run_demo(
    game: &mut ShowcaseGame,
    mut frame: impl FnMut(&mut ShowcaseGame, &InputState),
) -> Result<u32, &'static str> {
    let mut frames = 0u32;
    // Coins in scene order, then the goal.
    let mut targets = [Vec3::ZERO; 8];
    let mut n = 0;
    for (_, e) in game.world.iter().filter(|(_, e)| e.has_tag("coin")) {
        if n + 1 == targets.len() {
            return Err("too many coins for the demo route");
        }
        targets[n] = e.position();
        n += 1;
    }
    let Some(goal) = game.world.find("goal").and_then(|id| game.world.get(id)) else {
        return Err("no goal node");
    };
    targets[n] = goal.position();
    n += 1;
    // Settle on the ground first.
    for _ in 0..30 {
        frame(game, &InputState::default());
        frames += 1;
    }
    if !game.on_ground {
        return Err("hero did not land on the ground collider");
    }
    for (i, target) in targets[..n].iter().enumerate() {
        let is_goal = i == n - 1;
        let mut steps = 0;
        // Frames without progress: hop when stuck (crates, trees, a bank).
        let mut stuck = 0;
        loop {
            let done = if is_goal {
                game.reached_goal
            } else {
                game.coins as usize > i
            };
            if done {
                break;
            }
            steps += 1;
            if steps > 60 * 20 {
                return Err(if is_goal {
                    "never reached the goal"
                } else {
                    "a coin was never collected"
                });
            }
            // Steer straight at the target in camera space.
            let to = *target - game.pos;
            let (s, c) = (sin(game.yaw), cos(game.yaw));
            // Inverse of the walk basis in `update`.
            let fwd = -to.x * s + to.z * c;
            let right = to.x * c + to.z * s;
            let len = sqrt(fwd * fwd + right * right).max(1e-3);
            let mut input = InputState::default();
            input.stick = Vec2::new(right / len, fwd / len);
            // Hop when stuck against something (crates, trees).
            if stuck >= 20 {
                input.set(Button::A, true);
                stuck = 0;
            }
            let before = game.pos;
            frame(game, &input);
            frames += 1;
            let (dx, dz) = (game.pos.x - before.x, game.pos.z - before.z);
            if dx * dx + dz * dz < 0.02 * 0.02 {
                stuck += 1;
            } else {
                stuck = 0;
            }
        }
    }
    Ok(frames)
}

/// The baked scene (from the platform) must match the exported code node
/// for node, and must play: build the game from the blob and run the demo.
/// Console self-tests call this — it proves `[scenes.*]` baking, blob
/// loading and `BakedScene` parsing on the real target.
pub fn check_baked(
    platform: &dyn Platform,
    frame: impl FnMut(&mut ShowcaseGame, &InputState),
) -> Result<(), &'static str> {
    check_baked_in(platform, &mut ShowcaseGame::new(), frame)
}

/// [`check_baked`] in `game`, which it resets from the blob in place (no
/// second game on the stack: consoles pass the one they keep boxed).
pub fn check_baked_in(
    platform: &dyn Platform,
    game: &mut ShowcaseGame,
    mut frame: impl FnMut(&mut ShowcaseGame, &InputState),
) -> Result<(), &'static str> {
    let bytes = platform.blob(BAKED).ok_or("baked scene blob missing")?;
    let baked = BakedScene::parse(bytes).map_err(|_| "baked scene does not parse")?;
    let nodes = game.nodes();
    if baked.node_count() != nodes.len() {
        return Err("baked scene node count differs from the exported code");
    }
    for (a, b) in baked.nodes().zip(nodes) {
        if a.name != b.name
            || a.model != b.model
            || a.matrix != b.matrix
            || a.collider != b.collider
            || a.anim != b.anim
            || a.params != b.params
            || !a.tags.iter().eq(b.tags.iter())
            || !a.lod.iter().eq(b.lod.iter())
            || a.sound != b.sound
            || a.cell != b.cell
            || a.vis != b.vis
        {
            return Err("baked node differs from the exported code");
        }
    }
    // The typed data rides in the blob as it does in the code: the same
    // bytes (a v11 TSCN's section against the exported table).
    if baked.props_section().bytes() != game.props().bytes() {
        return Err("baked props differ from the exported code");
    }
    game.reset_from_scene(
        baked.nodes(),
        baked.props_section(),
        baked.camera(),
        baked.light(),
        baked.clear(),
        Vec2::new(320.0, 240.0),
    );
    run_demo(game, &mut frame).map(|_| ())
}

#[cfg(feature = "hot-reload")]
trino_game_api::export_game!(ShowcaseGame);

#[cfg(test)]
mod tests {
    #[test]
    fn write_blank_builds_the_same_game_as_blank() {
        // The N64's box is filled field by field; it must play like a
        // `blank()` copy.
        let mut a = Box::new(ShowcaseGame::blank());
        let mut b = Box::<ShowcaseGame>::new_uninit();
        // SAFETY: write_blank initializes every field.
        let mut b = unsafe {
            ShowcaseGame::write_blank(b.as_mut_ptr());
            b.assume_init()
        };
        a.reset(Vec2::new(320.0, 240.0));
        b.reset(Vec2::new(320.0, 240.0));
        let (ra, rb) = (
            run_demo(&mut a, |g, i| g.update(i, &mut NullAudio, 1.0 / 60.0)),
            run_demo(&mut b, |g, i| g.update(i, &mut NullAudio, 1.0 / 60.0)),
        );
        assert_eq!(ra, rb);
        assert_eq!((a.coins, a.pos), (b.coins, b.pos));
    }

    use super::*;
    use trino_core::scene::find;

    struct NullAudio;
    impl Audio for NullAudio {
        fn play_sound(&mut self, _: trino_core::SoundId) {}
        fn play_music(&mut self, _: trino_core::MusicId, _: bool) {}
        fn stop_music(&mut self) {}
        fn set_master_volume(&mut self, _: f32) {}
    }

    /// The warp pad reads three authored fields (issue #174): `to`, an
    /// entity reference to the exit marker, `lift` and `keep_speed`.
    #[test]
    fn the_warp_pad_reads_its_authored_props() {
        let mut g = ShowcaseGame::new();
        let at = |n: &str| NODES.iter().position(|x| x.name == n).unwrap();
        let (pad, exit) = (at("gameplay/warp-pad"), at("gameplay/warp-exit"));
        // The data is the scene's: the pad's node has props of kind warp,
        // and the reference is the exit's node index.
        let p = PROPS.props(pad).unwrap();
        assert_eq!(p.kind(), "warp");
        assert_eq!(p.get_ref("to"), Some(exit));
        assert_eq!(p.get_f32("lift"), Some(0.25));
        assert_eq!(p.get_bool("keep_speed"), Some(false));
        assert!(PROPS.props(exit).is_none(), "the exit marker has none");
        // The game took all three.
        let w = g.warp.expect("the pad is read at reset");
        assert_eq!(w.to, NODES[exit].position());
        assert_eq!((w.lift, w.keep_speed), (0.25, false));
        assert_eq!(g.world.get(w.trigger).unwrap().name, "gameplay/warp-pad");
        // Stepping on it puts the hero at the exit, `lift` above, at rest.
        g.teleport_hero(NODES[pad].position());
        g.vel = Vec3::new(1.0, 0.0, 1.0);
        g.update(&InputState::default(), &mut NullAudio, 1.0 / 60.0);
        let want = NODES[exit].position() + Vec3::new(0.0, 0.25 + HERO_HALF.y, 0.0);
        assert!(
            (g.pos - want).dot(g.pos - want) < 1e-6,
            "{:?} {want:?}",
            g.pos
        );
        assert_eq!(g.vel, Vec3::ZERO, "`keep_speed` is false");
        // With the third field on, the speed it came with is kept.
        let mut k = ShowcaseGame::new();
        k.warp = k.warp.map(|w| Warp {
            keep_speed: true,
            ..w
        });
        k.teleport_hero(NODES[pad].position());
        k.vel = Vec3::new(0.0, 0.0, 2.0);
        k.pickups();
        assert_eq!(k.vel.z, 2.0);
        assert!((k.pos.x - NODES[exit].position().x).abs() < 1e-4);
        // A scene without the data has no pad.
        g.reset_from_scene(
            NODES.iter().copied(),
            PropsSection::EMPTY,
            scene_consts::CAMERA,
            scene_consts::LIGHT,
            scene_consts::CLEAR,
            Vec2::new(320.0, 240.0),
        );
        assert!(g.warp.is_none());
    }

    #[test]
    fn scene_data_has_what_the_game_needs() {
        let g = ShowcaseGame::new();
        assert!(find(NODES, "spawn").is_some(), "spawn marker");
        assert_eq!(g.coins_left(), 5);
        assert_eq!(g.total_coins, 5);
        assert!(trino_core::scene::with_tag(NODES, "npc").count() >= 2);
        assert!(NODES.iter().any(|n| n.anim.is_some()));
        // Prefab parts are flattened in (tree instances -> trunk + leaves),
        // and their colliders come along.
        let trunk = NODES
            .iter()
            .find(|n| n.name.ends_with("tree-1/tree/trunk"))
            .unwrap();
        assert!(trunk.collider.is_some());
        // Coins are triggers, crates are solid.
        assert!(find(NODES, "coin-1").unwrap().collider.unwrap().trigger);
        assert!(!find(NODES, "crate-a").unwrap().collider.unwrap().trigger);
        assert!(g.world.len() == NODES.len(), "every node is a live entity");
        assert_eq!(g.world.sound_sources().count(), 2, "the river's murmurs");
        assert!(g.walker.is_some(), "a robot patrols the ford");
        assert!(g.pushable.is_some(), "a crate can be shoved in");
        assert!(
            g.world
                .with_tag("water")
                .filter_map(|id| g.world.get(id))
                .all(|e| e.params.water.is_some()),
            "the river is a water surface"
        );
    }

    /// Records what the game asks of the audio backend.
    #[derive(Default)]
    struct AudioLog {
        splash_sounds: u32,
        coin_sounds: u32,
        stingers: u32,
        voices_started: u32,
        loudest_voice: f32,
        next: u32,
    }

    impl Audio for AudioLog {
        fn play_sound(&mut self, _: trino_core::SoundId) {}
        fn play_music(&mut self, _: trino_core::MusicId, _: bool) {}
        fn stop_music(&mut self) {}
        fn set_master_volume(&mut self, _: f32) {}
        fn play_sound_with(&mut self, s: trino_core::SoundId, p: &trino_core::SoundParams) {
            if s == COIN_SOUND {
                assert!(p.volume > 0.0, "pickups happen next to the camera");
                self.coin_sounds += 1;
            }
            if s == SPLASH_SOUND {
                self.splash_sounds += 1;
            }
        }
        fn play_voice(
            &mut self,
            _: trino_core::SoundId,
            p: &trino_core::SoundParams,
            looped: bool,
        ) -> Option<trino_core::VoiceId> {
            assert!(looped, "ambience loops");
            self.voices_started += 1;
            self.loudest_voice = self.loudest_voice.max(p.volume);
            self.next += 1;
            Some(trino_core::VoiceId(self.next))
        }
        fn set_voice(&mut self, _: trino_core::VoiceId, p: &trino_core::SoundParams) {
            self.loudest_voice = self.loudest_voice.max(p.volume);
        }
        fn play_stinger(&mut self, m: trino_core::MusicId) {
            assert_eq!(m, FANFARE);
            self.stingers += 1;
        }
    }

    #[test]
    fn audio_is_positional_and_the_last_coin_plays_the_fanfare() {
        let mut g = ShowcaseGame::new();
        let mut log = AudioLog::default();
        run_demo(&mut g, |g, input| g.update(input, &mut log, 1.0 / 60.0)).unwrap();
        assert_eq!(log.coin_sounds, 5);
        assert_eq!(log.stingers, 1, "fanfare once, on the last coin");
        assert!(log.voices_started >= 1, "the pond's water loop started");
        assert!(log.loudest_voice > 0.0);
    }

    #[test]
    fn far_trees_switch_to_cheaper_lods() {
        let leaves = find(NODES, "tree-1/tree/leaves").unwrap();
        let p = leaves.position();
        let near = p + Vec3::new(0.0, 0.0, 5.0);
        let mid = p + Vec3::new(0.0, 0.0, 20.0);
        let far = p + Vec3::new(0.0, 0.0, 50.0);
        let id = trino_core::ModelId::from_path;
        assert_eq!(leaves.model_from(near), Some(id("models/tree-top")));
        assert_eq!(leaves.model_from(mid), Some(id("models/tree-top-far")));
        assert_eq!(leaves.model_from(far), None, "culled past the fog");
    }

    #[test]
    fn hero_lands_and_crates_block_it() {
        let mut g = ShowcaseGame::new();
        for _ in 0..60 {
            g.update(&InputState::default(), &mut NullAudio, 1.0 / 60.0);
        }
        assert!(g.on_ground, "ground collider holds the hero");
        assert!((g.pos.y - HERO_HALF.y).abs() < 1e-3, "y = {}", g.pos.y);
        // Teleport next to crate-a and walk into it: the box stops us.
        let c = find(NODES, "crate-a").unwrap();
        let wall = c.world_aabb().unwrap();
        g.pos = Vec3::new(wall.min.x - 2.0, HERO_HALF.y, wall.center().z);
        g.yaw = 0.0; // forward = +Z, right = +X
        let mut input = InputState::default();
        input.stick = Vec2::new(1.0, 0.0);
        for _ in 0..120 {
            g.update(&input, &mut NullAudio, 1.0 / 60.0);
        }
        assert!(
            g.pos.x <= wall.min.x - HERO_HALF.x + 1e-3,
            "walked through the crate: {} vs {}",
            g.pos.x,
            wall.min.x
        );
    }

    /// A pointer pressed at `at` on `screen`.
    fn touch(screen: Screen, at: Vec2) -> InputState {
        let mut s = InputState::default();
        s.pointer = Some(at);
        s.pointer_screen = screen.index();
        s.set_pointer_button(trino_core::PointerButton::Primary, true);
        s
    }

    /// Hit-testing: each button's corners are inside it, a pixel past
    /// each edge is not (`Rect::contains` is half-open), and no two
    /// buttons overlap.
    #[test]
    fn panel_buttons_hit_inside_and_miss_just_outside() {
        for t in panel::TOGGLES {
            let b = t.rect();
            let (x0, y0) = (b.pos.x, b.pos.y);
            let (x1, y1) = (x0 + b.size.x, y0 + b.size.y);
            for p in [
                Vec2::new(x0, y0),
                Vec2::new(x1 - 0.5, y0),
                Vec2::new(x0, y1 - 0.5),
                Vec2::new(x1 - 0.5, y1 - 0.5),
            ] {
                assert_eq!(panel::hit(p), Some(t), "{t:?} at {p:?}");
            }
            for p in [
                Vec2::new(x0 - 1.0, y0 + 5.0),
                Vec2::new(x1, y0 + 5.0),
                Vec2::new(x0 + 5.0, y0 - 1.0),
                Vec2::new(x0 + 5.0, y1),
            ] {
                assert_eq!(panel::hit(p), None, "{t:?} edge at {p:?}");
            }
            assert!(x0 >= 0.0 && y0 >= 0.0 && x1 <= 320.0 && y1 <= 240.0);
            for u in panel::TOGGLES.into_iter().filter(|&u| u != t) {
                assert!(!b.intersects(&u.rect()), "{t:?} overlaps {u:?}");
            }
        }
        assert_eq!(panel::hit(Vec2::new(160.0, 60.0)), None, "the metrics");
    }

    /// The probed fills are told apart by read-back (tolerance 24 per
    /// channel, RGB565 on the 3DS), from each other and from the 3DS
    /// shim's bottom-screen clear (an undrawn panel).
    #[test]
    fn panel_colors_are_far_apart_for_the_probes() {
        let colors = [
            panel::BG,
            panel::BTN_DEFAULT,
            panel::BTN_CHANGED,
            panel::BTN_HELD,
            Color::rgb(16, 18, 28),
        ];
        for (i, a) in colors.iter().enumerate() {
            for b in &colors[i + 1..] {
                let d = |x: u8, y: u8| x.abs_diff(y);
                let far = d(a.r, b.r).max(d(a.g, b.g)).max(d(a.b, b.b));
                assert!(far > 24 + 8, "{a:?} vs {b:?}: {far}");
            }
        }
    }

    /// Each toggle cycles through its values and back to the default.
    #[test]
    fn panel_toggles_cycle_back_to_the_default() {
        for (t, steps) in [
            (panel::Toggle::Camera, 3),
            (panel::Toggle::Light, 2),
            (panel::Toggle::Fog, 2),
            (panel::Toggle::Filter, 3),
            (panel::Toggle::Anim, 2),
        ] {
            let mut look = panel::Look::DEFAULT;
            for i in 1..=steps {
                look.apply(t);
                assert_eq!(look.changed(t), i < steps, "{t:?} after {i}");
                for u in panel::TOGGLES.into_iter().filter(|&u| u != t) {
                    assert!(!look.changed(u), "{t:?} changed {u:?}");
                }
            }
            assert_eq!(look, panel::Look::DEFAULT);
        }
    }

    /// Bottom-screen taps toggle on the press only (held does not
    /// repeat); the same spot clicked on the top screen does nothing; the
    /// pad buttons toggle the same options.
    #[test]
    fn panel_taps_and_pad_buttons_toggle_the_look() {
        let mut g = ShowcaseGame::new();
        let idle = InputState::default();
        let fog = panel::Toggle::Fog.rect();
        let at = fog.pos + fog.size * 0.5;
        g.update(&touch(Screen::Top, at), &mut NullAudio, 1.0 / 60.0);
        g.update(&idle, &mut NullAudio, 1.0 / 60.0);
        assert_eq!(g.look, panel::Look::DEFAULT, "top-screen clicks");
        g.update(&touch(Screen::Bottom, at), &mut NullAudio, 1.0 / 60.0);
        assert!(!g.look.fog, "a FOG tap");
        for _ in 0..5 {
            g.update(&touch(Screen::Bottom, at), &mut NullAudio, 1.0 / 60.0);
        }
        assert!(!g.look.fog, "held does not toggle again");
        g.update(&idle, &mut NullAudio, 1.0 / 60.0);
        g.update(&touch(Screen::Bottom, at), &mut NullAudio, 1.0 / 60.0);
        assert!(g.look.fog, "a second tap");
        g.update(&idle, &mut NullAudio, 1.0 / 60.0);
        // A tap between buttons does nothing.
        g.update(
            &touch(Screen::Bottom, Vec2::new(107.0, 130.0)),
            &mut NullAudio,
            1.0 / 60.0,
        );
        g.update(&idle, &mut NullAudio, 1.0 / 60.0);
        assert_eq!(g.look, panel::Look::DEFAULT, "the gap");
        for t in panel::TOGGLES {
            let mut press = InputState::default();
            press.set(t.button(), true);
            g.update(&press, &mut NullAudio, 1.0 / 60.0);
            assert!(g.look.changed(t), "{t:?} by {:?}", t.button());
            g.update(&idle, &mut NullAudio, 1.0 / 60.0);
        }
    }

    /// Pause freezes the animation clock; the SCENE preset is the scene's
    /// own camera; HIGH looks down more steeply than FOLLOW.
    #[test]
    fn panel_options_change_the_clock_and_the_camera() {
        let mut g = ShowcaseGame::new();
        let dt = 1.0 / 60.0;
        g.update(&InputState::default(), &mut NullAudio, dt);
        let t0 = g.time;
        g.look.paused = true;
        g.update(&InputState::default(), &mut NullAudio, dt);
        assert_eq!(g.time, t0, "paused");
        let follow = g.camera();
        g.look.camera = panel::CAMERA_HIGH;
        let high = g.camera();
        let rise =
            |c: Camera3| (c.eye.y - c.target.y) / sqrt((c.eye - c.target).dot(c.eye - c.target));
        assert!(rise(high) > rise(follow) + 0.1, "steeper");
        assert_eq!(high.target, follow.target, "still on the hero");
        g.look.camera = panel::CAMERA_SCENE;
        assert_eq!(g.camera(), scene::CAMERA);
    }

    /// Records what `render` asks of a renderer, per screen.
    #[derive(Default)]
    struct PerScreen {
        two: bool,
        screen: u8,
        rects: [u32; 2],
        models: [u32; 2],
        texts: [u32; 2],
        lights: Vec<Light>,
        filters: Vec<trino_core::TexFilter>,
    }

    impl Renderer for PerScreen {
        fn caps(&self) -> &trino_core::Caps {
            &trino_core::Caps::N3DS
        }
        fn begin_frame(&mut self, _: Color) {
            self.screen = 0;
        }
        fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &trino_core::SpriteParams) {}
        fn fill_rect(&mut self, _: trino_core::Rect, _: Color) {
            self.rects[self.screen as usize] += 1;
        }
        fn draw_text(&mut self, _: FontId, _: Vec2, _: &str, _: &TextParams) {
            self.texts[self.screen as usize] += 1;
        }
        fn draw_model(
            &mut self,
            _: trino_core::ModelId,
            _: &trino_core::Transform3,
            _: Material,
            _: &trino_core::ModelParams,
        ) {
            self.models[self.screen as usize] += 1;
        }
        fn set_light(&mut self, light: &Light) {
            self.lights.push(*light);
        }
        fn set_texture_filter(&mut self, filter: trino_core::TexFilter) {
            self.filters.push(filter);
        }
        fn end_frame(&mut self) {}
        fn second_screen(&self) -> Option<Vec2> {
            self.two.then_some(Vec2::new(320.0, 240.0))
        }
        fn set_screen(&mut self, screen: u8) {
            if self.two && screen == 1 {
                self.screen = 1;
            }
        }
        fn screen(&self) -> Screen {
            Screen::from_index(self.screen).unwrap()
        }
    }

    /// The panel draws only where `on_screen(Bottom)` succeeds, after the
    /// top's draws: a single screen gets the same top and nothing else.
    #[test]
    fn panel_draws_only_with_a_second_screen() {
        let mut one = PerScreen::default();
        let mut two = PerScreen {
            two: true,
            ..PerScreen::default()
        };
        let mut g = ShowcaseGame::new();
        g.render(&mut one);
        g.render(&mut two);
        // The showcase's top screen has no rectangles: any here would be
        // the panel landing on the only screen.
        assert_eq!(one.rects, [0, 0], "no panel on a single screen");
        assert_eq!(one.texts[1] + one.models[1], 0);
        assert_eq!(two.models[0], one.models[0], "the same top");
        assert_eq!(two.texts[0], one.texts[0]);
        assert!(two.models[0] > 20, "the scene: {}", two.models[0]);
        assert_eq!(two.models[1], 0, "the panel is 2D");
        assert_eq!(two.rects[1], 2 + panel::TOGGLES.len() as u32);
        // Title, coins, five metric lines, three labels per button.
        assert_eq!(two.texts[1], 2 + 5 + 3 * panel::TOGGLES.len() as u32);
    }

    /// The default look renders the scene as authored (its light, the
    /// target's default filter); the toggles reach the renderer.
    #[test]
    fn panel_options_reach_the_renderer() {
        let mut r = PerScreen::default();
        let mut g = ShowcaseGame::new();
        g.render(&mut r);
        assert_eq!(r.lights, [scene::LIGHT], "the scene's light, exactly");
        assert_eq!(r.filters, [trino_core::TexFilter::Default]);
        g.look.apply(panel::Toggle::Fog);
        g.look.apply(panel::Toggle::Filter);
        g.render(&mut r);
        assert!(!r.lights[1].fog.enabled(), "fog off");
        assert_eq!(r.lights[1].color, scene::LIGHT.color, "same light");
        assert_eq!(r.filters[1], trino_core::TexFilter::Point);
        g.look.apply(panel::Toggle::Light);
        g.render(&mut r);
        assert_ne!(r.lights[2].color, scene::LIGHT.color, "dusk");
        assert!(r.lights[2].ambient < scene::LIGHT.ambient);
    }

    /// The panel's frame rate counts drawn frames: a host that updates 32
    /// times per `render` (a self-test) reads ~2 fps, not the 60 of `dt`;
    /// one update per render reads 60.
    #[test]
    fn the_frame_rate_counts_drawn_frames() {
        let mut r = PerScreen::default();
        let idle = InputState::default();
        let mut g = ShowcaseGame::new();
        for _ in 0..40 {
            g.update(&idle, &mut NullAudio, 1.0 / 60.0);
            g.render(&mut r);
        }
        assert!((g.frame_dt() - 1.0 / 60.0).abs() < 1e-4, "{}", g.frame_dt());
        for _ in 0..60 {
            for _ in 0..32 {
                g.update(&idle, &mut NullAudio, 1.0 / 60.0);
            }
            g.render(&mut r);
        }
        let fps = 1.0 / g.frame_dt();
        assert!((1.8..2.0).contains(&fps), "{fps} fps");
    }

    /// The readout keeps a fixed width whatever the numbers (the panel's
    /// own glyph count, which `stats` reports next frame, must not move).
    #[test]
    fn metric_lines_have_a_fixed_width() {
        let lens = |dt: f32, s: &trino_core::FrameStats| {
            panel::metric_lines(dt, s).map(|l| l.as_str().len())
        };
        let mut big = trino_core::FrameStats {
            tris: 1_000_000,
            sprites: 123_456,
            models: 5_000,
            ..Default::default()
        };
        big.tnl.verts = 1_000_000;
        big.tnl.rsp_draws = 4_000;
        big.tnl.gpu_draws = 4_000;
        let base = lens(1.0 / 60.0, &trino_core::FrameStats::default());
        assert_eq!(lens(1.0 / 60.0, &big), base);
        assert_eq!(lens(0.5, &big), base);
        assert_eq!(lens(0.0, &big), base);
        let lines = panel::metric_lines(1.0 / 60.0, &trino_core::FrameStats::default());
        assert_eq!(lines[0].as_str(), "FRAME 16.7 MS 060 FPS");
        let mut hw = trino_core::FrameStats::default();
        (hw.tnl.gpu_draws, hw.tnl.gpu_tris) = (12, 1733);
        assert_eq!(
            panel::metric_lines(1.0 / 60.0, &hw)[4].as_str(),
            "HW DRAWS 012 TRIS 01733"
        );
        for l in &lines {
            assert!(l.as_str().len() * 12 <= 308, "{} fits", l.as_str());
        }
    }

    #[test]
    fn wading_into_the_river_splashes_and_ripples() {
        let mut g = ShowcaseGame::new();
        // Stand on the south bank, facing the river (+Z), then walk in.
        let c = river::COURSE[6];
        g.pos = Vec3::new(c.x, HERO_HALF.y, c.z - 3.0);
        g.yaw = 0.0;
        let mut audio = AudioLog::default();
        for _ in 0..10 {
            g.update(&InputState::default(), &mut audio, 1.0 / 60.0);
        }
        assert_eq!(g.splashes, 0, "dry on the bank");
        let mut input = InputState::default();
        input.stick = Vec2::new(0.0, 1.0);
        let mut deepest = f32::MAX;
        let mut most = 0;
        for _ in 0..90 {
            g.update(&input, &mut audio, 1.0 / 60.0);
            deepest = deepest.min(g.pos.y - HERO_HALF.y);
            most = most.max(g.ripples.len());
        }
        assert!(
            deepest < river::WATER_Y - 0.2,
            "walked down into the bed: {deepest}"
        );
        assert!(g.splashes >= 1, "entering the water splashes");
        assert!(most >= 2, "wading keeps rippling ({most})");
        assert!(audio.splash_sounds >= 1, "and is heard");
        // Out on the far bank: the ripples fade.
        for _ in 0..240 {
            g.update(&input, &mut audio, 1.0 / 60.0);
        }
        assert!(
            g.pos.y - HERO_HALF.y > -0.01,
            "climbed the far bank: {}",
            g.pos.y
        );
        assert!(!g.hero_wade.wet, "dry again");
    }

    #[test]
    fn the_robot_patrols_through_the_ford() {
        let mut g = ShowcaseGame::new();
        let id = g.walker.unwrap();
        let start = g.world.get(id).unwrap().position();
        let mut lowest = 0.0f32;
        for _ in 0..60 * 8 {
            g.update(&InputState::default(), &mut NullAudio, 1.0 / 60.0);
            lowest = lowest.min(g.world.get(id).unwrap().position().y);
        }
        assert!(lowest <= river::BED_Y + 1e-3, "it waded through: {lowest}");
        assert!(g.splashes >= 1, "and splashed");
        assert_ne!(g.world.get(id).unwrap().position(), start);
    }

    #[test]
    fn a_shoved_crate_falls_in_and_floats_away() {
        let mut g = ShowcaseGame::new();
        let id = g.pushable.unwrap();
        let home = g.world.get(id).unwrap().position();
        // Behind the crate (south), pushing north toward the river.
        g.pos = Vec3::new(home.x, HERO_HALF.y, home.z - 1.2);
        g.yaw = 0.0;
        let mut input = InputState::default();
        input.stick = Vec2::new(0.0, 1.0);
        let mut floated = false;
        for _ in 0..240 {
            g.update(&input, &mut NullAudio, 1.0 / 60.0);
            floated |= g.crate_state == CrateState::Floating;
        }
        assert!(floated, "shoved off the bank: {:?}", g.crate_state);
        assert!(g.splashes >= 1);
        assert!(
            g.world.get(id).unwrap().collider.is_none(),
            "a floating crate is no obstacle"
        );
        // It drifts downstream (east) and comes home.
        let x0 = g.world.get(id).unwrap().position().x;
        let idle = InputState::default();
        for _ in 0..60 {
            g.update(&idle, &mut NullAudio, 1.0 / 60.0);
        }
        assert!(g.world.get(id).unwrap().position().x > x0 + 0.5);
        for _ in 0..60 * 60 {
            g.update(&idle, &mut NullAudio, 1.0 / 60.0);
        }
        assert_eq!(g.crate_state, CrateState::Resting, "back home");
        assert_eq!(g.world.get(id).unwrap().position(), home);
        assert!(g.world.get(id).unwrap().collider.is_some());
    }

    #[test]
    fn scripted_run_collects_every_coin_and_wins() {
        let mut g = ShowcaseGame::new();
        let frames = run_demo(&mut g, |g: &mut ShowcaseGame, input: &InputState| {
            g.update(input, &mut NullAudio, 1.0 / 60.0);
        })
        .unwrap();
        assert_eq!(g.coins, 5);
        assert_eq!(g.coins_left(), 0, "collected coins are despawned");
        assert!(g.reached_goal);
        // The route wades across the river and shoves the loose crate in.
        assert!(g.splashes >= 2, "{} splashes", g.splashes);
        assert_ne!(g.crate_state, CrateState::Resting);
        assert!(frames < 60 * 90, "took {frames} frames");
    }
}
