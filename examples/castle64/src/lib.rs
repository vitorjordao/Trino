//! castle64 — um "Mario 64 de bolso" para estressar o pipeline 3D do Trino.
//!
//! Hub (pátio do castelo) + 3 fases de plataforma + sala do trono, tudo em
//! geometria de cubos vertex-lit (`draw_model`), com a física AABB do
//! engine (`trino_core::physics`), câmera orbital, moedas, estrelas,
//! inimigos com stomp, lava, plataformas móveis e HUD com texto bitmap —
//! zero alocação, `no_std`,
//! determinístico nas três plataformas.
//!
//! Controles (PC entre parênteses): stick/d-pad move relativo à câmera,
//! A (Z) pula, L/R (Q/E) giram a câmera, B (X) volta ao hub, Start (Enter)
//! reinicia a fase.
//!
//! On the PC and the Web, Select (Right Shift, a pad's Back) opens the
//! engine's ready-made Graphics page ([`trino_core::GraphicsOptions`], issue
//! #55) over the game, which waits while it is up; the consoles' quality is
//! fixed, so there Select does nothing.
//!
//! Two screens (3DS, and the PC's 3DS profile): the bottom screen shows a
//! map of the level, the counters around a spinning 3D star, and touch
//! buttons (camera left/right, back to the hub). Single-screen targets skip
//! it (`Renderer::on_screen` says no).
//!
//! Accessibility (issue #60): the stage doors take the player's
//! color-vision alternatives from `assets/palettes.ron` (the same tinted
//! draw, another color), and the coin, star and hurt sounds show captions
//! (`caption = ".."` in the manifest) when `Platform::access` asks for them.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]

// (The self-test's `door` step keeps a copy of a scene blob.)
extern crate alloc;

pub mod bot;
pub mod curves_gen;
pub mod entity_layout;
pub mod graph_crowd;
mod levels;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub mod linear_sky;
pub mod palette_mean;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub mod parallax;
pub mod perf;
pub mod progress;
// (Standard Rust on these targets only, and none of it in a console's image.)
pub mod selftest;
pub mod soak;
pub mod story_check;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub mod surface_maps;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub mod surface_palette;

use core::fmt::Write as _;
use levels::{BlockKind, DoorColor, LEVELS, Level, TOTAL_STARS};
use trino_core::math3d::{atan2, cos, sin};
use trino_core::physics::{self, Aabb, Box3, CharacterController, ControllerConfig, Surface, V3};
use trino_core::shadow::{ShadowCast, ShadowPlane, ShadowSettings};
use trino_core::{
    AccessBlob, AccessSettings, Audio, BillboardParams, Button, Camera3, CaptionStyle, Captions,
    Color, CvdMode, DEFAULT_LIGHT, FontId, Game, GraphicsOptions, InputState, Light, LightTier,
    LocalLight, Material, ModelId, ModelParams, MusicId, OptionsStyle, Outline, Platform,
    PointerButton, Rect, Renderer, Screen, Shading, SoundId, SpriteId, SpriteParams, TextAlign,
    TextBuf, TextParams, Transform3, Vec2, Vec3, ground_pool,
};
use trino_core::{
    AchievementId, AchievementList, AchievementState, AchievementTable, AchievementToast,
    OverlayStyle, StatId,
};
use trino_core::{LayerDepth, StereoSettings};

// ------------------------------------------------------------ handles ----

const M_GRASS: ModelId = ModelId::from_path("models/c64_block_grass");
const M_STONE: ModelId = ModelId::from_path("models/c64_block_stone");
const M_BRICK: ModelId = ModelId::from_path("models/c64_block_brick");
const M_CASTLE: ModelId = ModelId::from_path("models/c64_block_castle");
const M_ROOF: ModelId = ModelId::from_path("models/c64_block_roof");
const M_LAVA: ModelId = ModelId::from_path("models/c64_block_lava");
const M_STAR: ModelId = ModelId::from_path("models/c64_star");
const M_TORSO: ModelId = ModelId::from_path("models/c64_player_torso");
const M_ARM: ModelId = ModelId::from_path("models/c64_player_arm");
const M_LEG: ModelId = ModelId::from_path("models/c64_player_leg");
const M_BOAR: ModelId = ModelId::from_path("models/c64_boar");
/// Porta neutra gerada, tingida por destino (verde/vermelha/azul/cinza).
const M_DOOR_FRAME: ModelId = ModelId::from_path("models/c64_door_frame");
/// Entrada do castelo: a doorway do KayKit Dungeon Remastered (CC0) refeita
/// no Blender em 75 tris (`tools/blender/castle64_models.py`), mesmas medidas.
const M_DOOR_CASTLE: ModelId = ModelId::from_path("models/c64_door");
/// Torches: the showcase's lamp post, a flame, and the pool of light the
/// consoles draw under them (`ground_pool`).
const M_TORCH_POST: ModelId = ModelId::from_path("models/lamp-post");
const M_TORCH_FLAME: ModelId = ModelId::from_path("models/c64_torch_flame");
const M_LIGHT_POOL: ModelId = ModelId::from_path("models/c64_light_pool");
/// A torch's light: warm, at the bulb, reaching 5.5 m.
const TORCH_COLOR: Color = Color::rgb(255, 150, 70);
/// The PC's screen-space ambient occlusion (`trino_core::ao`).
const AMBIENT_OCCLUSION: trino_core::AmbientOcclusion = trino_core::AmbientOcclusion {
    radius: 0.6,
    intensity: 1.0,
    bias: 0.03,
    quality: trino_core::AoQuality::Medium,
};
/// The player's shadow (ADR 0025): a blob on the N64, the body's shape
/// projected on the 3DS, a shadow map on the PC.
const PLAYER_SHADOWS: ShadowSettings = ShadowSettings::DEFAULT;
/// The torso casts the blob; the limbs only where shapes are drawn.
const TORSO_SHADOW: ShadowCast = ShadowCast::auto(0.4);
const LIMB_SHADOW: ShadowCast = ShadowCast::auto(0.0);
const TORCH_HEIGHT: f32 = 2.45;
/// Where torches burn the room is dim: they light it. White (a colored
/// light sends every N64 draw to the CPU, `RspReject::ColoredLight`), low
/// and grazing, so the floor gets little of it.
const TORCH_ROOM_LIGHT: Light = Light {
    dir: Vec3::new(0.5, -0.3, 0.8),
    ambient: 0.3,
    ..DEFAULT_LIGHT
};
/// The castle floor's stone (`c64_block_castle`'s top), for the pools.
const FLOOR_STONE: Color = Color::rgb(240, 232, 210);
const TORCH_REACH: f32 = 5.5;

const S_COIN: SpriteId = SpriteId::from_path("sprites/coin");
/// World size of a coin billboard (the old 3D coin was 0.7 × 0.9).
const COIN_SIZE: f32 = 0.8;
const S_STAR: SpriteId = SpriteId::from_path("sprites/c64_star");
/// HUD text: the engine's default pixel font (atlas + glyph table).
const F_HUD: FontId = selftest::FONT;

const SND_JUMP: SoundId = SoundId::from_path("sounds/jump");
const SND_COIN: SoundId = SoundId::from_path("sounds/coin");
const SND_WIN: SoundId = SoundId::from_path("sounds/win");
const SND_HURT: SoundId = SoundId::from_path("sounds/beep");
const MUSIC: MusicId = MusicId::from_path("music/theme");

// ------------------------------------------------------------ tuning ----

/// Meio-tamanho do AABB do player (modelo tem ~1.1 de altura).
const PLAYER_HALF: Vec3 = Vec3::new(0.3, 0.55, 0.3);
const MOVE_SPEED: f32 = 5.5;
/// Aceleração no chão / no ar (u/s²) — movimento com inércia, não binário.
const ACCEL_GROUND: f32 = 30.0;
const ACCEL_AIR: f32 = 14.0;
/// Velocidade angular do corpo virando para a direção do movimento (rad/s).
const TURN_SPEED: f32 = 12.0;
const GRAVITY: f32 = 25.0;
const JUMP_VELOCITY: f32 = 9.0;
/// Soltar A cedo corta a subida até aqui (pulo de altura variável).
const JUMP_CUT: f32 = 3.5;
const MAX_FALL: f32 = 20.0;
const CAM_DIST: f32 = 7.0;
const CAM_HEIGHT: f32 = 3.2;
const CAM_SPEED: f32 = 2.2;
const STOMP_BOUNCE: f32 = 6.0;
const STAR_GET_SECS: f32 = 2.5;

/// Distância mínima da câmera quando o raycast a encosta numa parede.
const CAM_MIN_DIST: f32 = 2.0;
/// Stereo 3D on the 3DS top screen (issue #63): the eyes this fraction of
/// the camera's distance apart at the full 3D slider, converging on the
/// player — the horizon sits about 10 px behind the screen whatever the
/// camera's distance — and the HUD 6 px out of it.
const STEREO_SEPARATION: f32 = 0.05;
const HUD_DEPTH: LayerDepth = LayerDepth(6);

/// The stereo frame with the camera `cam_dist` from the player.
pub fn stereo_at(cam_dist: f32) -> StereoSettings {
    StereoSettings::new(cam_dist * STEREO_SEPARATION, cam_dist)
}
const MAX_SOLIDS: usize = 40;
const MAX_ENEMIES: usize = 4;
const CULL_FAR: f32 = 60.0;

const ENEMY_HALF: Vec3 = Vec3::new(0.3, 0.26, 0.34);

// ------------------------------------------------------ bottom screen ----

/// The level map on the bottom screen (320x240 pixels).
const PANEL_MAP: Rect = Rect::new(6.0, 26.0, 204.0, 208.0);
/// Touch buttons: held = the camera turns (like L/R); tapped = B.
const BTN_CAM_L: Rect = Rect::new(218.0, 152.0, 45.0, 34.0);
const BTN_CAM_R: Rect = Rect::new(269.0, 152.0, 45.0, 34.0);
const BTN_HUB: Rect = Rect::new(218.0, 194.0, 96.0, 34.0);

// ------------------------------------------------------------- state ----

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Playing,
    /// Pegou uma estrela: pausa festiva, depois volta ao hub.
    StarGet(f32),
}

// snippet: enemy-state
#[derive(Clone, Copy, Default)]
struct EnemyState {
    t: f32,
    pos: Vec3,
    yaw: f32,
    alive: bool,
}
// snippet: end

/// Um sólido do frame + o que ele significa para o gameplay.
#[derive(Clone, Copy)]
struct Solid {
    aabb: Aabb,
    lava: bool,
    /// Índice do mover que gerou este sólido, se houver.
    mover: Option<usize>,
}

const EMPTY_SOLID: Solid = Solid {
    aabb: Aabb::new(Vec3::ZERO, Vec3::ZERO),
    lava: false,
    mover: None,
};

pub struct Castle64Game {
    /// Centro do AABB do player.
    pub pos: Vec3,
    pub vel: Vec3,
    pub on_ground: bool,
    pub level: usize,
    /// Bitmask das estrelas coletadas (bit por nível).
    pub stars: u8,
    yaw: f32,
    cam_yaw: f32,
    state: State,
    coins_taken: [u32; LEVELS.len()],
    enemies: [EnemyState; MAX_ENEMIES],
    standing_mover: Option<usize>,
    /// The engine's character controller (#66) moves the player: `pos`,
    /// `vel` and `on_ground` stay the game's (the bot, the HUD and the
    /// tests read them) and go through it each frame. Every option of it
    /// is off, so it moves exactly as castle64's own loop did.
    body: CharacterController<f32>,
    /// Frames the controller climbed a ledge and followed the ground down
    /// (issue #115: its options are on; the tests and the evidence count).
    pub steps_climbed: u32,
    pub snaps: u32,
    /// Relógio do nível (anima movers/moedas; zera ao trocar de nível).
    level_time: f32,
    /// Fase do ciclo de caminhada (braços/pernas articulados).
    walk_phase: f32,
    screen: Vec2,
    music_started: bool,
    prev: InputState,
    /// The Graphics page (PC and Web).
    pub graphics: GraphicsOptions,
    /// The player's accessibility settings (`Platform::access`, each frame).
    access: AccessSettings,
    /// The project's `access/data`: the doors' color-vision alternatives
    /// and the sounds' captions.
    access_data: AccessBlob,
    pub captions: Captions,
    /// The captions' texts (`assets/i18n/en-US.ron`).
    strings: trino_core::ui::StringsBlob,
    /// Achievements (issue #61): the unlock popup, the list (Y opens it),
    /// the table and state as of the last update, and what the platform
    /// last heard (coins, stars, stomps, the level for presence).
    pub toast: AchievementToast,
    pub achievement_list: Option<AchievementList>,
    ach_table: AchievementTable<'static>,
    ach_state: AchievementState,
    reported: (u32, u32, u32, usize),
    stomps: u32,
    /// The save (issue #121): off unless the host asks
    /// ([`with_saves`](Castle64Game::with_saves)), so tests, self-tests,
    /// benchmarks and replays never read or write the player's progress.
    saves: SaveState,
}

/// Where castle64's save stands (`progress`).
#[derive(Clone, Copy, Default)]
struct SaveState {
    on: bool,
    loaded: bool,
    /// The medium holds a newer version's save: never overwrite it.
    blocked: bool,
    /// The progress last handed to `save_begin`.
    written: Option<progress::Progress>,
    /// What the boot's read found (`Platform::save_status`).
    status: trino_core::SaveStatus,
}

/// What a snapshot never brings in ([`Game::load_state`], issue #117):
/// this process's blob borrows and its host's state.
struct HostLocal {
    access_data: AccessBlob,
    captions: Captions,
    strings: trino_core::ui::StringsBlob,
    ach_table: AchievementTable<'static>,
    ach_state: AchievementState,
    reported: (u32, u32, u32, usize),
    access: AccessSettings,
    screen: Vec2,
    saves: SaveState,
}

impl HostLocal {
    fn take(g: &Castle64Game) -> HostLocal {
        HostLocal {
            access_data: g.access_data,
            captions: g.captions,
            strings: g.strings,
            ach_table: g.ach_table,
            ach_state: g.ach_state,
            reported: g.reported,
            access: g.access,
            screen: g.screen,
            saves: g.saves,
        }
    }

    fn put(self, g: &mut Castle64Game) {
        g.access_data = self.access_data;
        g.captions = self.captions;
        g.strings = self.strings;
        g.ach_table = self.ach_table;
        g.ach_state = self.ach_state;
        g.reported = self.reported;
        g.access = self.access;
        g.screen = self.screen;
        g.saves = self.saves;
    }
}

/// castle64's achievements (`assets/achievements.ron`).
pub const ACH_FIRST_COIN: AchievementId = AchievementId::new("FIRST_COIN");
pub const ACH_FIRST_STAR: AchievementId = AchievementId::new("FIRST_STAR");
pub const ACH_BOAR_STOMP: AchievementId = AchievementId::new("BOAR_STOMP");
pub const STAT_COINS: StatId = StatId::new("COINS");
pub const STAT_STARS: StatId = StatId::new("STARS");

// snippet: controller-config
/// The player's body for the engine controller: castle64's box, gravity
/// and fall cap, 120 substeps a second, with the controller's options on
/// (issue #115): ledges up to [`STEP_HEIGHT`] are climbed while walking and
/// the body follows the ground down as far, so short box edges and the
/// movers' lips no longer stop a run or launch it.
fn player_body() -> ControllerConfig<f32> {
    ControllerConfig {
        step_height: STEP_HEIGHT,
        snap_down: STEP_HEIGHT,
        ..ControllerConfig::new(PLAYER_HALF.into(), GRAVITY, MAX_FALL)
    }
}
// snippet: end

/// The highest ledge the player walks up without jumping (m).
pub const STEP_HEIGHT: f32 = 0.3;

/// Onda triangular 0..1 com período 1.
fn tri_wave(t: f32) -> f32 {
    let p = t - (t as i32) as f32;
    let p = if p < 0.0 { p + 1.0 } else { p };
    if p < 0.5 { p * 2.0 } else { 2.0 - p * 2.0 }
}

fn lerp3(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    a + (b - a) * t
}

fn mover_min(m: &levels::Mover, time: f32) -> Vec3 {
    lerp3(m.a, m.b, tri_wave(time / m.period))
}

impl Castle64Game {
    pub fn new(screen: Vec2) -> Self {
        let mut game = Castle64Game {
            pos: Vec3::ZERO,
            vel: Vec3::ZERO,
            on_ground: false,
            level: 0,
            stars: 0,
            yaw: 0.0,
            cam_yaw: 0.0,
            state: State::Playing,
            coins_taken: [0; LEVELS.len()],
            enemies: [EnemyState::default(); MAX_ENEMIES],
            standing_mover: None,
            body: CharacterController::new(player_body(), V3::ZERO),
            steps_climbed: 0,
            snaps: 0,
            level_time: 0.0,
            walk_phase: 0.0,
            screen,
            music_started: false,
            prev: InputState::default(),
            graphics: GraphicsOptions::new(),
            access: AccessSettings::DEFAULT,
            access_data: AccessBlob::new(),
            captions: Captions::new(),
            strings: trino_core::ui::StringsBlob::new("en-US"),
            toast: AchievementToast::new(),
            achievement_list: None,
            ach_table: AchievementTable::EMPTY,
            ach_state: AchievementState::EMPTY,
            reported: (0, 0, 0, usize::MAX),
            stomps: 0,
            saves: SaveState {
                on: false,
                loaded: false,
                blocked: false,
                written: None,
                status: trino_core::SaveStatus::Unknown,
            },
        };
        game.goto_level(0);
        game
    }

    /// Read the progress at the first update and save it when it moves
    /// (issue #121). The playing hosts turn it on; tests, the self-tests,
    /// the perf scenes and replays leave it off.
    pub fn with_saves(mut self) -> Self {
        self.set_saves(true);
        self
    }

    /// [`with_saves`](Self::with_saves) in place: the consoles' hosts use
    /// it, so the game is never moved by value on the N64's 64 KB stack.
    pub fn set_saves(&mut self, on: bool) {
        self.saves.on = on;
    }

    /// What the boot's save read found (`Unknown` before it, or with saves
    /// off).
    pub fn save_status(&self) -> trino_core::SaveStatus {
        self.saves.status
    }

    /// The progress as the save holds it.
    pub fn progress(&self) -> progress::Progress {
        progress::Progress {
            stars: self.stars,
            coins: self.coins_taken,
            stomps: self.stomps,
        }
    }

    /// Load the save once, then write the progress whenever it changed,
    /// one EEPROM block a frame on the N64 (`save_begin` + `save_step`).
    fn persist(&mut self, platform: &mut dyn Platform) {
        if !self.saves.on {
            return;
        }
        if !self.saves.loaded {
            self.saves.loaded = true;
            let mut buf = [0u8; progress::MAX];
            if let Ok(l) = trino_core::save::load_game(self, platform, &mut buf, progress::VERSION)
            {
                self.saves.status = l.status;
                if l.from > progress::VERSION
                    || l.status == trino_core::SaveStatus::UnsupportedVersion
                {
                    self.saves.blocked = true;
                    platform.log("castle64: the save is from a newer version: not saving\n");
                } else if let Some((p, ach)) = progress::Progress::decode(&buf[..l.len]) {
                    self.stars = p.stars;
                    self.coins_taken = p.coins;
                    self.stomps = p.stomps;
                    if let Some(a) = ach {
                        platform.restore_achievements(&a);
                    }
                }
                match l.status {
                    trino_core::SaveStatus::RecoveredFromBackup => {
                        platform.log("castle64: the save came back from its backup\n")
                    }
                    trino_core::SaveStatus::Corrupted => {
                        platform.log("castle64: the save was damaged: starting over\n")
                    }
                    _ => {}
                }
            }
            self.saves.written = Some(self.progress());
        }
        // snippet: save-write
        let now = self.progress();
        if !self.saves.blocked && self.saves.written != Some(now) {
            let table = AchievementTable::from_platform(platform).unwrap_or(self.ach_table);
            let state = platform.achievements();
            let mut data = [0u8; progress::MAX];
            let mut tagged = [0u8; progress::MAX];
            if let Some(n) = now.encode(&table, &state, &mut data)
                && let Some(k) =
                    trino_core::save::write_versioned(progress::VERSION, &data[..n], &mut tagged)
                && platform.save_begin(&tagged[..k]).is_ok()
            {
                self.saves.written = Some(now);
            }
        }
        let _ = platform.save_step(2_000);
        // snippet: end
    }

    /// Back to the state [`new`](Self::new) builds, in place (a replay
    /// starts from it: issue #67). Field by field, so the game is never
    /// built by value on the N64's 64 KB stack.
    pub fn reset(&mut self) {
        self.pos = Vec3::ZERO;
        self.vel = Vec3::ZERO;
        self.on_ground = false;
        self.level = 0;
        self.stars = 0;
        self.yaw = 0.0;
        self.cam_yaw = 0.0;
        self.state = State::Playing;
        self.coins_taken = [0; LEVELS.len()];
        self.enemies = [EnemyState::default(); MAX_ENEMIES];
        self.standing_mover = None;
        self.body = CharacterController::new(player_body(), V3::ZERO);
        self.level_time = 0.0;
        self.walk_phase = 0.0;
        self.music_started = false;
        self.prev = InputState::default();
        self.graphics = GraphicsOptions::new();
        self.access = AccessSettings::DEFAULT;
        self.captions = Captions::new();
        self.toast = AchievementToast::new();
        self.achievement_list = None;
        self.ach_state = AchievementState::EMPTY;
        self.reported = (0, 0, 0, usize::MAX);
        self.stomps = 0;
        // A replay or a recording starts here: it never touches the save.
        self.saves = SaveState::default();
        self.goto_level(0);
    }

    fn cur(&self) -> &'static Level {
        LEVELS[self.level]
    }

    /// Entra num nível (ou re-spawna no atual): reposiciona player, câmera
    /// e inimigos. Moedas/estrelas coletadas persistem na sessão.
    /// Público para harnesses de teste/screenshot.
    pub fn goto_level(&mut self, level: usize) {
        self.level = level;
        let l = self.cur();
        self.pos = l.spawn + Vec3::new(0.0, PLAYER_HALF.y + 0.01, 0.0);
        self.vel = Vec3::ZERO;
        self.on_ground = false;
        self.cam_yaw = l.spawn_yaw;
        self.yaw = atan2(-sin(l.spawn_yaw), -cos(l.spawn_yaw));
        self.standing_mover = None;
        self.level_time = 0.0;
        self.enemies = [EnemyState::default(); MAX_ENEMIES];
        for (i, def) in l.enemies.iter().take(MAX_ENEMIES).enumerate() {
            self.enemies[i] = EnemyState {
                t: 0.0,
                pos: def.a,
                yaw: 0.0,
                alive: true,
            };
        }
    }

    pub fn total_coins(&self) -> u32 {
        let mut n = 0;
        for taken in &self.coins_taken {
            n += taken.count_ones();
        }
        n
    }

    pub fn star_count(&self) -> u32 {
        (self.stars & ((1 << TOTAL_STARS) - 1)).count_ones()
    }

    /// Monta a lista de sólidos do frame. Ordem: blocos, movers, portas
    /// trancadas — os índices dos movers são `n_blocks..n_blocks+n_movers`.
    fn build_solids(&self, out: &mut [Solid; MAX_SOLIDS]) -> usize {
        let l = self.cur();
        let mut n = 0;
        for b in l.blocks {
            if n == MAX_SOLIDS {
                break;
            }
            out[n] = Solid {
                aabb: Aabb::new(b.min, b.min + b.size),
                lava: b.kind == BlockKind::Lava,
                mover: None,
            };
            n += 1;
        }
        for (i, m) in l.movers.iter().enumerate() {
            if n == MAX_SOLIDS {
                break;
            }
            let min = mover_min(m, self.level_time);
            out[n] = Solid {
                aabb: Aabb::new(min, min + m.size),
                lava: false,
                mover: Some(i),
            };
            n += 1;
        }
        for p in l.portals {
            if n == MAX_SOLIDS {
                break;
            }
            if self.star_count() < p.need as u32 {
                out[n] = Solid {
                    aabb: Aabb::from_center_half(
                        p.pos + Vec3::new(0.0, 1.0, 0.0),
                        Vec3::new(0.7, 1.0, 0.45),
                    ),
                    lava: false,
                    mover: None,
                };
                n += 1;
            }
        }
        n
    }

    /// This frame's collision as the engine's [`physics::Solid`]s: the
    /// level's blocks first (static: a game would grid them once per
    /// level), then the movers and the locked doors (`n_static` returned
    /// first). The `physics` self-test step times castle64's own queries on
    /// them, scanned and gridded.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn frame_solids(&self, out: &mut [physics::Solid]) -> (usize, usize) {
        let mut solids = [EMPTY_SOLID; MAX_SOLIDS];
        let n = self.build_solids(&mut solids);
        let blocks = self.cur().blocks.len().min(n);
        let n = n.min(out.len());
        for (o, s) in out.iter_mut().zip(&solids[..n]) {
            *o = physics::Solid::new(s.aabb, physics::LAYER_DEFAULT);
        }
        (blocks.min(n), n)
    }

    /// The player's body and its camera ray this frame (target, direction,
    /// length): the queries castle64 runs per frame.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn frame_queries(&self) -> (ControllerConfig<f32>, Vec3, Vec3, Vec3, f32) {
        let target = self.pos + Vec3::new(0.0, 0.9, 0.0);
        let back = Vec3::new(
            sin(self.cam_yaw) * CAM_DIST,
            CAM_HEIGHT,
            cos(self.cam_yaw) * CAM_DIST,
        );
        let want = trino_core::math3d::sqrt(back.dot(back));
        (player_body(), self.pos, target, back * (1.0 / want), want)
    }

    /// Tell the platform what changed since the last frame: the coin and
    /// star stats (their thresholds unlock `COINS_25` and `ALL_STARS`), the
    /// first coin, star and stomp, the level for presence. Nothing when
    /// nothing changed, so a frame costs one comparison.
    fn report_services(&mut self, platform: &mut dyn Platform) {
        let now = (
            self.total_coins(),
            self.star_count(),
            self.stomps,
            self.level,
        );
        if now == self.reported {
            return;
        }
        let (coins, stars, stomps, level) = now;
        if coins != self.reported.0 && coins > 0 {
            platform.set_stat(STAT_COINS, coins as i32);
            platform.unlock(ACH_FIRST_COIN);
        }
        if stars != self.reported.1 && stars > 0 {
            platform.set_stat(STAT_STARS, stars as i32);
            platform.unlock(ACH_FIRST_STAR);
        }
        if stomps != self.reported.2 && stomps > 0 {
            platform.unlock(ACH_BOAR_STOMP);
        }
        if level != self.reported.3 {
            match level {
                0 => platform.set_presence(trino_core::StrKey::new("presence.hub"), &[]),
                n => platform.set_presence(
                    trino_core::StrKey::new("presence.stage"),
                    &[trino_core::Arg::int("stage", n as i64)],
                ),
            }
        }
        if let Some(t) = AchievementTable::from_platform(platform) {
            self.ach_table = t;
        }
        self.ach_state = platform.achievements();
        self.reported = now;
    }

    fn overlay_style(&self) -> OverlayStyle {
        OverlayStyle {
            font: F_HUD,
            ..OverlayStyle::DEFAULT.with_access(&self.access)
        }
    }

    /// Hand the game's player state to the controller.
    fn load_body(&mut self) {
        self.body.pos = self.pos.into();
        self.body.vel = self.vel.into();
        self.body.on_ground = self.on_ground;
    }

    fn respawn(&mut self, audio: &mut dyn Audio) {
        audio.play_sound(SND_HURT);
        self.goto_level(self.level);
    }
}

impl Game for Castle64Game {
    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        input: &InputState,
        audio: &mut dyn Audio,
        dt: f32,
    ) {
        // The save first: the first frame already plays the loaded progress.
        self.persist(platform);
        // Select opens the Graphics page where the host offers presets;
        // the game waits while it is up.
        if !self.graphics.is_open()
            && platform.quality_info().is_some()
            && input.just_pressed(&self.prev, Button::Select)
        {
            self.graphics.open();
        }
        if self.graphics.is_open() {
            self.graphics.update(platform, input, &self.prev);
            self.prev = *input;
            return;
        }
        // Y opens the achievements list; Y or B closes it. The game waits.
        if input.just_pressed(&self.prev, Button::Y) {
            self.achievement_list = match self.achievement_list {
                Some(_) => None,
                None => Some(AchievementList::new()),
            };
            if let Some(t) = AchievementTable::from_platform(platform) {
                self.ach_table = t;
            }
            self.ach_state = platform.achievements();
            self.prev = *input;
            return;
        }
        if let Some(list) = &mut self.achievement_list {
            if input.just_pressed(&self.prev, Button::B) {
                self.achievement_list = None;
            } else {
                list.update(input, &self.ach_table);
            }
            self.prev = *input;
            return;
        }
        self.access = platform.access();
        self.captions
            .configure(self.access_data.get(platform), &self.access);
        self.strings.get(platform);
        // Everything the game plays goes through the caption queue.
        let mut captions = self.captions;
        captions.update(dt);
        self.update(input, &mut captions.wrap(audio), dt);
        self.captions = captions;
        self.report_services(platform);
        self.toast.update(platform, dt);
    }

    /// castle64 saved nothing before version 1: an untagged save (version
    /// 0) has nothing to bring forward, so the game starts over.
    fn migrate_save(&mut self, _from: u16, _data: &mut [u8], _len: usize) -> Option<usize> {
        None
    }

    fn update(&mut self, input: &InputState, audio: &mut dyn Audio, dt: f32) {
        // snippet: music
        if !self.music_started {
            self.music_started = true;
            audio.play_music(MUSIC, true);
        }
        // snippet: end

        if let State::StarGet(timer) = self.state {
            let left = timer - dt;
            if left <= 0.0 {
                self.state = State::Playing;
                self.goto_level(0);
            } else {
                self.state = State::StarGet(left);
            }
            self.prev = *input;
            return;
        }

        self.level_time += dt;
        let l = self.cur();

        // Câmera orbital: L/R (ou os botões da tela de baixo) giram em
        // torno do player.
        if input.is_down(Button::L) || touching(input, BTN_CAM_L) {
            self.cam_yaw += CAM_SPEED * dt;
        }
        if input.is_down(Button::R) || touching(input, BTN_CAM_R) {
            self.cam_yaw -= CAM_SPEED * dt;
        }

        // snippet: input-move
        // Movement relative to the camera (the stick is Y-up).
        let mut dir_in = input.stick;
        if input.is_down(Button::DpadLeft) {
            dir_in.x = -1.0;
        }
        if input.is_down(Button::DpadRight) {
            dir_in.x = 1.0;
        }
        if input.is_down(Button::DpadUp) {
            dir_in.y = 1.0;
        }
        if input.is_down(Button::DpadDown) {
            dir_in.y = -1.0;
        }
        // snippet: end
        let fwd = Vec3::new(-sin(self.cam_yaw), 0.0, -cos(self.cam_yaw));
        let right = Vec3::new(0.0, 1.0, 0.0).cross(fwd);
        let mut move_dir = fwd * dir_in.y + right * dir_in.x;
        let move_len = trino_core::math3d::sqrt(move_dir.dot(move_dir));
        if move_len > 1.0 {
            move_dir = move_dir * (1.0 / move_len);
        }

        // Movimento com inércia: a velocidade PERSEGUE o alvo (aceleração no
        // chão, controle reduzido no ar) em vez de trocar instantaneamente.
        let target = move_dir * MOVE_SPEED;
        let accel = if self.on_ground {
            ACCEL_GROUND
        } else {
            ACCEL_AIR
        } * dt;
        self.vel.x += (target.x - self.vel.x).clamp(-accel, accel);
        self.vel.z += (target.z - self.vel.z).clamp(-accel, accel);

        // O corpo gira suavemente para onde anda (yaw com velocidade máxima).
        let speed = trino_core::math3d::sqrt(self.vel.x * self.vel.x + self.vel.z * self.vel.z);
        if speed > 0.4 {
            let want = atan2(self.vel.x, self.vel.z);
            let mut d = want - self.yaw;
            while d > core::f32::consts::PI {
                d -= core::f32::consts::TAU;
            }
            while d < -core::f32::consts::PI {
                d += core::f32::consts::TAU;
            }
            let max = TURN_SPEED * dt;
            self.yaw += d.clamp(-max, max);
        }

        // Ciclo de caminhada avança com a velocidade real no chão.
        if self.on_ground {
            self.walk_phase += speed * dt * 1.9;
        }

        // snippet: controller-jump
        self.load_body();
        if self
            .body
            .jump(input.just_pressed(&self.prev, Button::A), JUMP_VELOCITY)
        {
            self.vel = self.body.vel.into();
            self.on_ground = false;
            audio.play_sound(SND_JUMP);
        }
        // snippet: end
        // Pulo variável: soltar A cedo corta a subida.
        if !self.on_ground && self.vel.y > JUMP_CUT && !input.is_down(Button::A) {
            self.vel.y = JUMP_CUT;
        }

        // Plataformas móveis: quem está em cima é carregado pelo delta.
        if let Some(mi) = self.standing_mover
            && let Some(m) = l.movers.get(mi)
        {
            let prev = mover_min(m, self.level_time - dt);
            let cur = mover_min(m, self.level_time);
            self.pos += cur - prev;
        }

        // Física com substeps fixos (≤ 1/120 s) — sem tunneling.
        let mut solids = [EMPTY_SOLID; MAX_SOLIDS];
        let n_solids = self.build_solids(&mut solids);
        let mut boxes = [Aabb::new(Vec3::ZERO, Vec3::ZERO); MAX_SOLIDS];
        for i in 0..n_solids {
            boxes[i] = solids[i].aabb;
        }
        // snippet: controller-step
        let mut surfaces = [Surface::solid(Box3::new(V3::ZERO, V3::ZERO)); MAX_SOLIDS];
        for i in 0..n_solids {
            surfaces[i] = Surface::solid(Box3::from_aabb(&boxes[i]));
        }
        self.load_body();
        let rep = self.body.step(dt, &surfaces[..n_solids], &[]);
        self.steps_climbed += rep.stepped as u32;
        self.snaps += rep.snapped as u32;
        self.pos = self.body.pos.into();
        self.vel = self.body.vel.into();
        self.on_ground = rep.on_ground;
        self.standing_mover = rep.standing_on.and_then(|i| solids[i].mover);
        // snippet: end

        // Lava e queda no vazio.
        let feet = Aabb::from_center_half(self.pos, PLAYER_HALF);
        let touched_lava = solids[..n_solids].iter().any(|s| {
            s.lava
                && feet.overlaps(&Aabb::new(
                    s.aabb.min,
                    s.aabb.max + Vec3::new(0.0, 0.12, 0.0),
                ))
        });
        if touched_lava || self.pos.y < l.kill_y {
            self.respawn(audio);
            self.prev = *input;
            return;
        }

        // Moedas.
        for (i, c) in l.coins.iter().enumerate() {
            let bit = 1u32 << i;
            if self.coins_taken[self.level] & bit == 0 {
                let d = self.pos - *c;
                if d.dot(d) < 0.85 * 0.85 {
                    self.coins_taken[self.level] |= bit;
                    audio.play_sound(SND_COIN);
                }
            }
        }

        // Estrela do nível.
        if let Some(star) = l.star
            && self.stars & l.star_bit == 0
        {
            let d = self.pos - star;
            if d.dot(d) < 0.9 * 0.9 {
                self.stars |= l.star_bit;
                audio.play_sound(SND_WIN);
                self.state = State::StarGet(STAR_GET_SECS);
                self.prev = *input;
                return;
            }
        }

        // Portas destrancadas teleportam.
        for p in l.portals {
            if self.star_count() >= p.need as u32 {
                let trigger = Aabb::from_center_half(
                    p.pos + Vec3::new(0.0, 1.0, 0.0),
                    Vec3::new(0.7, 1.0, 0.6),
                );
                if feet.overlaps(&trigger) {
                    audio.play_sound(SND_JUMP);
                    self.goto_level(p.dest);
                    self.prev = *input;
                    return;
                }
            }
        }

        // B (ou o botão HUB da tela de baixo) volta ao hub; Start
        // reinicia o nível.
        let hub_tap =
            input.pointer_pressed(&self.prev, PointerButton::Primary) && touching(input, BTN_HUB);
        if self.level != 0 && (input.just_pressed(&self.prev, Button::B) || hub_tap) {
            self.goto_level(0);
            self.prev = *input;
            return;
        }
        if input.just_pressed(&self.prev, Button::Start) {
            self.goto_level(self.level);
            self.prev = *input;
            return;
        }

        // Inimigos: patrulha + stomp/dano.
        for (i, def) in l.enemies.iter().take(MAX_ENEMIES).enumerate() {
            let e = &mut self.enemies[i];
            if !e.alive {
                continue;
            }
            let path = def.b - def.a;
            let path_len = trino_core::math3d::sqrt(path.dot(path));
            let path_len = if path_len < 0.001 { 0.001 } else { path_len };
            e.t += def.speed / path_len * dt * 0.5;
            let phase = tri_wave(e.t);
            let prev_pos = e.pos;
            e.pos = lerp3(def.a, def.b, phase);
            let delta = e.pos - prev_pos;
            if delta.dot(delta) > 1e-8 {
                e.yaw = atan2(delta.x, delta.z);
            }
            let ebox =
                Aabb::from_center_half(e.pos + Vec3::new(0.0, ENEMY_HALF.y, 0.0), ENEMY_HALF);
            if feet.overlaps(&ebox) {
                // Stomp: caindo com os pés acima da base do inimigo (margem
                // generosa — a queda pode atravessar meio corpo num frame).
                let player_feet_y = self.pos.y - PLAYER_HALF.y;
                if self.vel.y < -1.0 && player_feet_y > e.pos.y + 0.1 {
                    e.alive = false;
                    self.stomps += 1;
                    self.vel.y = STOMP_BOUNCE;
                    audio.play_sound(SND_COIN);
                } else {
                    self.respawn(audio);
                    self.prev = *input;
                    return;
                }
            }
        }

        self.prev = *input;
    }

    /// Everything the next update depends on (issue #67): the player and
    /// its controller, the camera's yaw, the level, its clock and enemies,
    /// what was collected, the overlays that pause the game and the buttons
    /// held last frame (edges are pressed against them). Not the captions,
    /// the toast or the services: they only show.
    fn state_hash(&self) -> Option<u64> {
        let mut h = trino_core::StateHasher::new();
        h.vec3(self.pos).vec3(self.vel).bool(self.on_ground);
        h.usize(self.level).u8(self.stars);
        h.f32(self.yaw).f32(self.cam_yaw);
        match self.state {
            State::Playing => h.u8(0),
            State::StarGet(t) => h.u8(1).f32(t),
        };
        for c in &self.coins_taken {
            h.u32(*c);
        }
        // snippet: state-hash-enemies
        for e in &self.enemies {
            h.f32(e.t).vec3(e.pos).f32(e.yaw).bool(e.alive);
        }
        // snippet: end
        h.u32(self.standing_mover.map_or(u32::MAX, |m| m as u32));
        let b = &self.body;
        h.f32(b.pos.x).f32(b.pos.y).f32(b.pos.z);
        h.f32(b.vel.x).f32(b.vel.y).f32(b.vel.z).bool(b.on_ground);
        h.f32(self.level_time).f32(self.walk_phase);
        h.bool(self.music_started).u32(self.prev.button_bits());
        h.bool(self.graphics.is_open())
            .bool(self.achievement_list.is_some());
        h.u32(self.stomps);
        Some(h.value())
    }

    /// The whole game, byte for byte (issue #117): the PC's crash tail
    /// snapshots it every 30 s so `crash-*.trec` replays to the crash, and
    /// `TRINO_RECORD_FROM` / `cargo xtask replay cut` start recordings
    /// mid-game.
    fn state_size(&self) -> usize {
        trino_core::snapshot::size_of_raw::<Castle64Game>()
    }

    // snippet: save-state
    fn save_state(&self, out: &mut [u8]) -> Option<usize> {
        // SAFETY: plain data (no_std, no alloc): values, arrays, `'static`
        // borrows of baked blobs.
        unsafe { trino_core::snapshot::save_raw(self, out) }
    }
    // snippet: end

    /// The sim comes from the snapshot; what belongs to this process and
    /// its host stays (issue #117: a crash tail or a cut recording is
    /// loaded by another process, whose blobs, and binary, sit elsewhere):
    /// the borrows of the access, string and achievement blobs, the caption
    /// queue, the services' state, the player's settings, the screen and
    /// the save policy (a replay never writes the player's progress).
    fn load_state(&mut self, bytes: &[u8]) -> bool {
        let local = HostLocal::take(self);
        // SAFETY: as `save_state`. The fields that could hold another
        // process's addresses are overwritten below before anything reads
        // them.
        let ok = unsafe { trino_core::snapshot::load_raw(self, bytes) };
        local.put(self);
        ok
    }

    fn portable_state(&self) -> bool {
        true
    }

    fn render(&mut self, renderer: &mut dyn Renderer) {
        let l = self.cur();
        renderer.begin_frame(l.sky);

        // Sólidos do frame: câmera (raycast) e sombra usam a mesma lista.
        let mut solids = [EMPTY_SOLID; MAX_SOLIDS];
        let n_solids = self.build_solids(&mut solids);
        let mut boxes = [Aabb::new(Vec3::ZERO, Vec3::ZERO); MAX_SOLIDS];
        for i in 0..n_solids {
            boxes[i] = solids[i].aabb;
        }

        // Câmera orbital com colisão: encurta a distância até o primeiro
        // sólido entre o alvo e a posição desejada (não atravessa paredes).
        let target = self.pos + Vec3::new(0.0, 0.9, 0.0);
        let back = Vec3::new(
            sin(self.cam_yaw) * CAM_DIST,
            CAM_HEIGHT,
            cos(self.cam_yaw) * CAM_DIST,
        );
        let want = trino_core::math3d::sqrt(back.dot(back));
        let dir = back * (1.0 / want);
        let hit = physics::raycast_distance(target, dir, want, &boxes[..n_solids]);
        let cam_dist = (hit - 0.4).clamp(CAM_MIN_DIST, want);
        // snippet: camera-light
        let camera = Camera3 {
            eye: target + dir * cam_dist,
            target,
            ..Camera3::default()
        };
        // Stereo before the first draw: the player on the screen's plane
        // (the 3DS draws two eyes while its slider is up; elsewhere a no-op).
        renderer.set_stereo(Some(&stereo_at(cam_dist)));
        renderer.set_camera(&camera);
        // Light is renderer state and outlives a frame: declare it every
        // frame, or the game inherits whatever drew before (on consoles the
        // self-test's showcase leaves its colored, fogged light behind).
        let light = if l.torches.is_empty() {
            DEFAULT_LIGHT
        } else {
            TORCH_ROOM_LIGHT
        };
        renderer.set_light(&light);
        // snippet: end
        // Screen-space ambient occlusion: contact shadows where the
        // characters, doors and platforms meet the floor. The PC runs it;
        // the consoles ignore it (cleared by begin_frame, like the torches).
        renderer.set_ambient_occlusion(Some(&AMBIENT_OCCLUSION));
        // Torches: one flickering local light each, declared before the
        // draws they light (cleared by begin_frame). The PC shades them per
        // pixel; the consoles per vertex (the first `max_local_lights`),
        // which can't light a 24 m floor with vertices only at its corners,
        // so they also draw the pool each light throws on the floor.
        let mut torches = [LocalLight::point(Vec3::ZERO, TORCH_COLOR, TORCH_REACH); 4];
        let n_torches = l.torches.len().min(torches.len());
        for (i, t) in l.torches.iter().take(n_torches).enumerate() {
            let k = i as f32 * 1.7;
            let flicker = 1.0
                + 0.12 * sin(self.level_time * 9.0 + k)
                + 0.06 * sin(self.level_time * 23.0 + k * 2.3);
            torches[i] = LocalLight::point(
                *t + Vec3::new(0.0, TORCH_HEIGHT, 0.0),
                TORCH_COLOR,
                TORCH_REACH,
            )
            .with_intensity(1.3 * flicker);
        }
        let torches = &torches[..n_torches];
        renderer.set_local_lights(torches);
        let eye = camera.eye;
        // A engine ordena os triângulos do batch entre meshes; aqui só
        // cortamos o que está longe demais.
        let visible = |p: Vec3| {
            let d = p - eye;
            d.dot(d) < CULL_FAR * CULL_FAR
        };
        let plain = ModelParams::default();

        let block_model = |k: BlockKind| match k {
            BlockKind::Grass => M_GRASS,
            BlockKind::Stone => M_STONE,
            BlockKind::Brick => M_BRICK,
            BlockKind::Castle => M_CASTLE,
            BlockKind::Roof => M_ROOF,
            BlockKind::Lava => M_LAVA,
        };

        for b in l.blocks {
            let center = b.min + b.size * 0.5;
            if !visible(center) {
                continue;
            }
            // snippet: draw-model
            // Lava pulses through a per-draw tint (ModelParams).
            let params = if b.kind == BlockKind::Lava {
                let glow = 190 + (65.0 * tri_wave(self.level_time * 0.6)) as u8;
                ModelParams::tinted(Color::rgb(255, glow, glow))
            } else if !torches.is_empty() {
                // Polished stone where torches burn: their highlights on
                // the PC (per-vertex targets ignore gloss).
                ModelParams { gloss: 70, ..plain }
            } else {
                plain
            };
            renderer.draw_model(
                block_model(b.kind),
                &Transform3 {
                    position: center,
                    rotation: Vec3::ZERO,
                    scale: b.size,
                },
                Material::VertexLit,
                &params,
            );
            // snippet: end
        }
        // Per vertex, a post its own torch lights would run the N64's CPU
        // T&L (~1.7 ms each, measured in ares): there the posts are a flat
        // dark iron instead.
        // snippet: caps-tier
        let per_vertex = renderer.caps().light_tier == LightTier::PerVertex;
        let post = if per_vertex {
            ModelParams {
                tint: Color::rgb(70, 66, 74),
                shading: Shading::Unlit,
                ..plain
            }
        } else {
            plain
        };
        // snippet: end
        for t in l.torches.iter().take(n_torches) {
            renderer.draw_model(
                M_TORCH_POST,
                &Transform3 {
                    position: *t,
                    ..Transform3::default()
                },
                Material::VertexLit,
                &post,
            );
            renderer.draw_model(
                M_TORCH_FLAME,
                &Transform3 {
                    position: *t + Vec3::new(0.0, TORCH_HEIGHT - 0.12, 0.0),
                    ..Transform3::default()
                },
                Material::VertexLit,
                &ModelParams {
                    shading: Shading::Unlit,
                    ..plain
                },
            );
        }
        if per_vertex {
            // Opaque discs (they stay on the N64's RSP), wide and dim to
            // small and bright: the floor as the room's light shows it
            // (the T&L's own sum), plus the torch's light on the stone.
            let d = light.dir.normalized();
            let up = if d.y < 0.0 { -d.y } else { 0.0 };
            let room = |ambient: u8, direct: u8| {
                (light.ambient * ambient as f32 + (1.0 - light.ambient) * up * direct as f32)
                    / 255.0
            };
            for torch in torches {
                let Some(pool) = ground_pool(torch, 0.0) else {
                    continue;
                };
                for (i, (r, k)) in [(1.0f32, 0.18f32), (0.55, 0.5)].into_iter().enumerate() {
                    let ch = |stone: u8, ambient: u8, direct: u8, pool: u8| {
                        let s = stone as f32;
                        (s * room(ambient, direct) + s * pool as f32 * k / 255.0).min(255.0) as u8
                    };
                    let (st, a, c, p) = (FLOOR_STONE, light.ambient_color, light.color, pool.color);
                    renderer.draw_model(
                        M_LIGHT_POOL,
                        &Transform3 {
                            position: pool.center + Vec3::new(0.0, 0.01 + 0.01 * i as f32, 0.0),
                            rotation: Vec3::ZERO,
                            scale: Vec3::new(pool.radius * r, 1.0, pool.radius * r),
                        },
                        Material::VertexLit,
                        &ModelParams {
                            tint: Color::rgb(
                                ch(st.r, a.r, c.r, p.r),
                                ch(st.g, a.g, c.g, p.g),
                                ch(st.b, a.b, c.b, p.b),
                            ),
                            shading: Shading::Unlit,
                            ..plain
                        },
                    );
                }
            }
        }
        for m in l.movers {
            let min = mover_min(m, self.level_time);
            let center = min + m.size * 0.5;
            if visible(center) {
                renderer.draw_model(
                    block_model(m.kind),
                    &Transform3 {
                        position: center,
                        rotation: Vec3::ZERO,
                        scale: m.size,
                    },
                    Material::VertexLit,
                    &plain,
                );
            }
        }

        // Portas: a dourada do castelo é a doorway (KayKit, CC0, refeita no
        // Blender); as de fase são a porta neutra tingida.
        for p in l.portals {
            if !visible(p.pos) {
                continue;
            }
            let locked = self.star_count() < p.need as u32;
            let (model, scale, open_tint) = match p.color {
                DoorColor::Green => (M_DOOR_FRAME, Vec3::ONE, Color::rgb(95, 205, 95)),
                DoorColor::Red => (M_DOOR_FRAME, Vec3::ONE, Color::rgb(230, 95, 80)),
                DoorColor::Blue => (M_DOOR_FRAME, Vec3::ONE, Color::rgb(95, 130, 235)),
                DoorColor::Gold => (
                    M_DOOR_CASTLE,
                    // Doorway de 4x4 do pack escalada para a fachada.
                    Vec3::new(0.62, 0.62, 0.62),
                    Color::rgb(255, 225, 140),
                ),
            };
            let params = if locked {
                ModelParams::tinted(Color::rgb(115, 115, 120))
            } else {
                ModelParams::tinted(self.door_tint(p.color, open_tint))
            };
            renderer.draw_model(
                model,
                &Transform3 {
                    position: p.pos,
                    rotation: Vec3::new(0.0, p.yaw, 0.0),
                    scale,
                },
                Material::VertexLit,
                &params,
            );
        }

        // Moedas: billboards do sprite do HUD — sem T&L (no N64 cada moeda
        // 3D custava ~0.4 ms). O giro é a largura |cos|, com um mínimo para
        // o quad nunca degenerar de perfil.
        let turn = cos(self.level_time * 3.0);
        let width = if turn < 0.0 { -turn } else { turn }.max(0.15);
        let coin = BillboardParams {
            size: Vec2::new(COIN_SIZE * width, COIN_SIZE),
            ..BillboardParams::DEFAULT
        };
        for (i, c) in l.coins.iter().enumerate() {
            if self.coins_taken[self.level] & (1 << i) == 0 && visible(*c) {
                let bob = Vec3::new(0.0, tri_wave(self.level_time * 0.5) * 0.2, 0.0);
                renderer.draw_billboard(S_COIN, *c + bob, &coin);
            }
        }

        // Estrela do nível (se ainda não coletada).
        if let Some(star) = l.star
            && self.stars & l.star_bit == 0
        {
            let pulse = 1.0 + tri_wave(self.level_time * 0.8) * 0.15;
            renderer.draw_model(
                M_STAR,
                &Transform3 {
                    position: star,
                    rotation: Vec3::new(0.0, self.level_time * 1.5, 0.0),
                    scale: Vec3::new(pulse, pulse, pulse),
                },
                Material::VertexLit,
                &plain,
            );
        }

        // Sala do trono: estrela gigante com brilho pulsante (tint).
        if self.level == 4 {
            let warm = 200 + (55.0 * tri_wave(self.level_time * 0.5)) as u8;
            renderer.draw_model(
                M_STAR,
                &Transform3 {
                    position: Vec3::new(0.0, 2.5 + tri_wave(self.level_time * 0.3) * 0.5, 0.0),
                    rotation: Vec3::new(0.0, self.level_time, 0.0),
                    scale: Vec3::new(4.0, 4.0, 4.0),
                },
                Material::VertexLit,
                &ModelParams::tinted(Color::rgb(255, 255, warm)),
            );
        }

        // Javalis de patrulha.
        for i in 0..l.enemies.len().min(MAX_ENEMIES) {
            let e = self.enemies[i];
            if e.alive && visible(e.pos) {
                // High contrast: the boars ringed in red-orange.
                let ring = Outline::new(
                    Color::rgb(255, 90, 40),
                    e.pos + Vec3::new(0.0, 0.3, 0.0),
                    0.6,
                );
                trino_core::access::draw_outlined(
                    renderer,
                    &camera,
                    M_BOAR,
                    &Transform3 {
                        position: e.pos,
                        rotation: Vec3::new(0.0, e.yaw, 0.0),
                        scale: Vec3::ONE,
                    },
                    Material::VertexLit,
                    &plain,
                    self.access.high_contrast.then_some(&ring),
                );
            }
        }

        // The player's shadow (the landing read): the engine's, onto the
        // top of the solid under the player (blob and planar tiers; the
        // map shades every surface).
        let feet_y = self.pos.y - PLAYER_HALF.y;
        let mut under: Option<&Aabb> = None;
        for s in &solids[..n_solids] {
            let a = &s.aabb;
            if self.pos.x > a.min.x - 0.05
                && self.pos.x < a.max.x + 0.05
                && self.pos.z > a.min.z - 0.05
                && self.pos.z < a.max.z + 0.05
                && a.max.y <= feet_y + 0.05
                && under.is_none_or(|u| a.max.y > u.max.y)
            {
                under = Some(a);
            }
        }
        if let Some(a) = under {
            renderer.set_shadow_receivers(&[ShadowPlane::top_of(a.min, a.max)]);
        }
        renderer.set_shadows(Some(&PLAYER_SHADOWS));

        // Player articulado: tronco + braços/pernas com pivô no ombro e no
        // quadril — ciclo de caminhada real (o z-buffer resolve as juntas).
        {
            let feet = self.pos - Vec3::new(0.0, PLAYER_HALF.y, 0.0);
            let speed = trino_core::math3d::sqrt(self.vel.x * self.vel.x + self.vel.z * self.vel.z);
            let stride = (speed / MOVE_SPEED).min(1.0);
            let swing = sin(self.walk_phase) * 0.85 * stride;
            // No ar: braços para cima, pernas encolhidas.
            let airborne = !self.on_ground;
            let (arm_l, arm_r, leg_l, leg_r) = if airborne {
                (-2.4, -2.4, 0.55, 0.9)
            } else {
                (swing, -swing, -swing, swing)
            };
            let (sy, cy) = (sin(self.yaw), cos(self.yaw));
            // Offset local (x, y, z) girado pelo yaw do corpo.
            let joint = |ox: f32, oy: f32, oz: f32| {
                feet + Vec3::new(ox * cy + oz * sy, oy, -ox * sy + oz * cy)
            };
            // High contrast: every part ringed around one sphere (the
            // whole body), so no part's copy paints onto another.
            let ring = Outline::new(
                trino_core::access::OUTLINE_COLOR,
                feet + Vec3::new(0.0, 0.55, 0.0),
                0.75,
            );
            let ring = self.access.high_contrast.then_some(ring);
            let part = |renderer: &mut dyn Renderer, model: ModelId, at: Vec3, pitch: f32| {
                let shadow = if model == M_TORSO {
                    TORSO_SHADOW
                } else {
                    LIMB_SHADOW
                };
                trino_core::access::draw_outlined(
                    renderer,
                    &camera,
                    model,
                    &Transform3 {
                        position: at,
                        rotation: Vec3::new(pitch, self.yaw, 0.0),
                        scale: Vec3::ONE,
                    },
                    Material::VertexLit,
                    &ModelParams { shadow, ..plain },
                    ring.as_ref(),
                );
            };
            part(renderer, M_TORSO, feet, 0.0);
            part(renderer, M_ARM, joint(-0.32, 0.66, 0.0), arm_l);
            part(renderer, M_ARM, joint(0.32, 0.66, 0.0), arm_r);
            part(renderer, M_LEG, joint(-0.13, 0.36, 0.0), leg_l);
            part(renderer, M_LEG, joint(0.13, 0.36, 0.0), leg_r);
        }

        // Estrela comemorativa sobre o player durante o StarGet.
        if let State::StarGet(t) = self.state {
            renderer.draw_model(
                M_STAR,
                &Transform3 {
                    position: self.pos + Vec3::new(0.0, 1.3, 0.0),
                    rotation: Vec3::new(0.0, t * 8.0, 0.0),
                    scale: Vec3::new(0.8, 0.8, 0.8),
                },
                Material::VertexLit,
                &plain,
            );
        }

        // ---- HUD (sprites por cima do 3D) ----
        // Out of the screen in stereo, in front of the world.
        renderer.set_layer_depth(HUD_DEPTH);
        // snippet: hud-text
        // Counters as bitmap text (no allocator: fixed TextBuf + write!).
        let text_k = self.access.clamped().text_factor();
        let hud_scale = (2.0 * text_k).min(3.0);
        let hud = TextParams {
            scale: hud_scale,
            ..TextParams::DEFAULT
        };
        let mut buf = TextBuf::<8>::new();
        let _ = write!(buf, "x{:02}", self.total_coins().min(99));
        renderer.draw_sprite(S_COIN, Vec2::new(6.0, 6.0), &SpriteParams::default());
        renderer.draw_text(F_HUD, Vec2::new(26.0, 6.0), buf.as_str(), &hud);
        // snippet: end
        let star_w = renderer.measure_text(F_HUD, "x99", hud_scale).x;
        let star_text_x = if text_k <= 1.01 {
            self.screen.x - 50.0
        } else {
            self.screen.x - star_w.max(44.0) - 6.0
        };
        renderer.draw_sprite(
            S_STAR,
            Vec2::new(star_text_x - 20.0, 6.0),
            &SpriteParams {
                scale: Vec2::new(2.0, 2.0),
                ..Default::default()
            },
        );
        buf.clear();
        let _ = write!(buf, "x{:02}", self.star_count().min(99));
        renderer.draw_text(F_HUD, Vec2::new(star_text_x, 6.0), buf.as_str(), &hud);

        // Star get: estrela grande no centro da tela + legenda.
        if matches!(self.state, State::StarGet(_)) {
            renderer.draw_sprite(
                S_STAR,
                self.screen * 0.5 - Vec2::new(32.0, 48.0),
                &SpriteParams {
                    scale: Vec2::new(8.0, 8.0),
                    ..Default::default()
                },
            );
            renderer.draw_text(
                F_HUD,
                Vec2::new(self.screen.x * 0.5, self.screen.y * 0.5 + 24.0),
                "STAR GET!",
                &TextParams {
                    scale: hud_scale,
                    tint: Color::rgb(255, 230, 90),
                    align: TextAlign::Center,
                },
            );
        }

        // The Graphics page, over everything on the top screen.
        if self.graphics.is_open() {
            let k = if self.screen.x >= 560.0 { 2.0 } else { 1.0 };
            let style = OptionsStyle {
                scale: k,
                line: 12.0 * k,
                width: 260.0 * k,
                ..OptionsStyle::DEFAULT
            };
            let size = self.graphics.size(&style);
            self.graphics
                .draw(renderer, F_HUD, (self.screen - size) * 0.5, &style);
        }

        // Achievements: the list (Y) over everything, the unlock popup.
        let style = self.overlay_style();
        let strings: &dyn trino_core::ui::UiStrings = match self.strings.table() {
            Some(t) => t,
            None => &trino_core::ui::NoStrings,
        };
        if let Some(list) = &mut self.achievement_list {
            list.draw(renderer, strings, &self.ach_table, &self.ach_state, &style);
        }
        self.toast.draw(renderer, strings, &self.ach_table, &style);

        // Captions over the top screen, last (nothing while none is up).
        match self.strings.table() {
            Some(t) => self.captions.draw(renderer, t, &self.caption_style()),
            None => self
                .captions
                .draw(renderer, &trino_core::ui::NoStrings, &self.caption_style()),
        }

        renderer.set_layer_depth(LayerDepth::SCREEN);

        // ---- Bottom screen (3DS touch screen / PC 3DS profile) ----
        // Single-screen targets refuse it: no extra work there.
        if renderer.on_screen(Screen::Bottom) {
            self.render_bottom(renderer);
        }

        renderer.end_frame();
    }
}

// snippet: touch-button
/// The pointer holds `button` on the bottom screen (a touch, or the mouse
/// on the PC's simulated touch screen). Top-screen clicks never count.
fn touching(input: &InputState, button: Rect) -> bool {
    input.pointer_down(PointerButton::Primary)
        && input
            .pointer_on(Screen::Bottom)
            .is_some_and(|p| button.contains(p))
}
// snippet: end

/// Map color of a block kind.
fn map_color(kind: BlockKind) -> Color {
    match kind {
        BlockKind::Grass => Color::rgb(76, 150, 64),
        BlockKind::Stone => Color::rgb(118, 118, 128),
        BlockKind::Brick => Color::rgb(150, 82, 60),
        BlockKind::Castle => Color::rgb(196, 186, 164),
        BlockKind::Roof => Color::rgb(164, 52, 62),
        BlockKind::Lava => Color::rgb(240, 104, 32),
    }
}

impl Castle64Game {
    /// A stage door's open tint: its color, or the alternative the
    /// player's color-vision mode takes from `assets/palettes.ron`.
    fn door_tint(&self, door: DoorColor, base: Color) -> Color {
        let name = match door {
            DoorColor::Green => "castle64.door.green",
            DoorColor::Red => "castle64.door.red",
            DoorColor::Blue => "castle64.door.blue",
            DoorColor::Gold => return base,
        };
        if self.access.cvd == CvdMode::Off {
            return base;
        }
        self.access_data
            .data()
            .and_then(|d| d.color(name, self.access.cvd))
            .unwrap_or(base)
    }

    /// Captions in the HUD's font.
    fn caption_style(&self) -> CaptionStyle {
        CaptionStyle {
            font: F_HUD,
            ..CaptionStyle::DEFAULT
        }
    }

    /// The player's accessibility settings as the game last read them.
    pub fn access(&self) -> AccessSettings {
        self.access
    }
}

impl Castle64Game {
    /// The bottom screen: a top-down map of the level (2D rectangles), the
    /// counters around a spinning 3D star (3D on the second screen, with
    /// its own camera) and the touch buttons. Called after
    /// `on_screen(Screen::Bottom)` succeeded.
    fn render_bottom(&self, renderer: &mut dyn Renderer) {
        let l = self.cur();
        let label = TextParams {
            scale: 2.0,
            ..TextParams::DEFAULT
        };
        // Title bar: the level's name.
        renderer.fill_rect(Rect::new(0.0, 0.0, 320.0, 20.0), Color::rgb(36, 44, 84));
        renderer.draw_text(F_HUD, Vec2::new(6.0, 1.0), l.name, &label);

        // Map: x to the right, +z (toward the castle at the spawn) up.
        let (mut lo, mut hi) = (Vec2::new(f32::MAX, f32::MAX), Vec2::new(f32::MIN, f32::MIN));
        for b in l.blocks {
            lo = Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.z));
            hi = Vec2::new(hi.x.max(b.min.x + b.size.x), hi.y.max(b.min.z + b.size.z));
        }
        let span = (hi.x - lo.x).max(hi.y - lo.y).max(1.0);
        let k = PANEL_MAP.size.x.min(PANEL_MAP.size.y) / span;
        let origin =
            PANEL_MAP.pos + (PANEL_MAP.size - Vec2::new(hi.x - lo.x, hi.y - lo.y) * k) * 0.5;
        let to_map =
            |x: f32, z: f32| Vec2::new(origin.x + (x - lo.x) * k, origin.y + (hi.y - z) * k);
        let area = |min: Vec3, size: Vec3| {
            let p = to_map(min.x, min.z + size.z);
            Rect {
                pos: p,
                size: Vec2::new((size.x * k).max(1.0), (size.z * k).max(1.0)),
            }
        };
        let dot = |at: Vec3, r: f32| {
            let p = to_map(at.x, at.z);
            Rect::new(p.x - r, p.y - r, r * 2.0, r * 2.0)
        };
        renderer.fill_rect(PANEL_MAP, Color::rgb(10, 12, 22));
        for b in l.blocks {
            renderer.fill_rect(area(b.min, b.size), map_color(b.kind));
        }
        for m in l.movers {
            let min = mover_min(m, self.level_time);
            renderer.fill_rect(area(min, m.size), Color::rgb(170, 170, 190));
        }
        for p in l.portals {
            let open = self.star_count() >= p.need as u32;
            let c = if open {
                Color::rgb(255, 225, 140)
            } else {
                Color::rgb(90, 90, 96)
            };
            renderer.fill_rect(dot(p.pos, 3.0), c);
        }
        for (i, c) in l.coins.iter().enumerate() {
            if self.coins_taken[self.level] & (1 << i) == 0 {
                renderer.fill_rect(dot(*c, 1.5), Color::rgb(255, 214, 40));
            }
        }
        if let Some(star) = l.star
            && self.stars & l.star_bit == 0
        {
            renderer.fill_rect(dot(star, 3.0), Color::rgb(255, 250, 170));
        }
        for e in &self.enemies[..l.enemies.len().min(MAX_ENEMIES)] {
            if e.alive {
                renderer.fill_rect(dot(e.pos, 2.5), Color::rgb(200, 40, 40));
            }
        }
        // The player, and a tick where it faces.
        renderer.fill_rect(dot(self.pos, 3.0), Color::WHITE);
        let ahead = self.pos + Vec3::new(sin(self.yaw), 0.0, cos(self.yaw)) * (5.0 / k);
        renderer.fill_rect(dot(ahead, 1.0), Color::WHITE);

        // Counters: a spinning 3D star (its own camera: the bottom screen
        // projects to 320x240) over the star count, then the coins.
        renderer.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 0.0, -4.0),
            target: Vec3::ZERO,
            ..Camera3::default()
        });
        renderer.draw_model(
            M_STAR,
            &Transform3 {
                // About (266, 54) on the bottom screen. The star is a flat
                // bipyramid: pitched to face the camera, then spun about
                // the view axis (Euler XYZ: the roll comes last).
                position: Vec3::new(2.04, 1.27, 0.0),
                rotation: Vec3::new(1.25, 0.0, self.level_time * 2.0),
                scale: Vec3::new(1.1, 1.1, 1.1),
            },
            Material::VertexLit,
            &ModelParams::default(),
        );
        let centered = TextParams {
            align: TextAlign::Center,
            ..label
        };
        let mut buf = TextBuf::<8>::new();
        let _ = write!(buf, "x{:02}", self.star_count().min(99));
        renderer.draw_text(F_HUD, Vec2::new(266.0, 88.0), buf.as_str(), &centered);
        buf.clear();
        let _ = write!(buf, "x{:02}", self.total_coins().min(99));
        renderer.draw_sprite(S_COIN, Vec2::new(226.0, 118.0), &SpriteParams::default());
        renderer.draw_text(F_HUD, Vec2::new(246.0, 118.0), buf.as_str(), &label);

        // Touch buttons, lit while held.
        let button = |renderer: &mut dyn Renderer, r: Rect, text: &str, on: bool| {
            let bg = if !on {
                Color::rgb(44, 48, 64)
            } else if touching(&self.prev, r) {
                Color::rgb(90, 130, 220)
            } else {
                Color::rgb(60, 80, 140)
            };
            let fg = if on {
                Color::WHITE
            } else {
                Color::rgb(110, 110, 120)
            };
            renderer.fill_rect(r, bg);
            renderer.draw_text(
                F_HUD,
                r.pos + Vec2::new(r.size.x * 0.5, r.size.y * 0.5 - 10.0),
                text,
                &TextParams {
                    tint: fg,
                    ..centered
                },
            );
        };
        button(renderer, BTN_CAM_L, "<", true);
        button(renderer, BTN_CAM_R, ">", true);
        button(renderer, BTN_HUB, "HUB", self.level != 0);
    }
}

// Hot-reload exports (trino_game_update / trino_game_render / version).
trino_game_api::export_game!(Castle64Game);

// ------------------------------------------------------------- tests ----

#[cfg(test)]
mod tests {
    use super::*;

    /// A replay starts from `reset`: it must be `new`, hash for hash, and
    /// the hash must see what the game plays with.
    #[test]
    fn reset_is_new_and_the_hash_follows_the_sim() {
        let screen = Vec2::new(320.0, 240.0);
        let fresh = Castle64Game::new(screen);
        let mut g = Castle64Game::new(screen);
        let h0 = fresh.state_hash().unwrap();
        let mut a = CountAudio {
            sounds: 0,
            music: 0,
        };
        let mut run = InputState::default();
        run.stick = Vec2::new(0.0, 1.0);
        for _ in 0..30 {
            g.update(&run, &mut a, 1.0 / 60.0);
        }
        assert_ne!(
            g.state_hash().unwrap(),
            h0,
            "30 frames of running move the hash"
        );
        g.reset();
        assert_eq!(g.state_hash().unwrap(), h0);
        std::println!(
            "Castle64Game: {} bytes",
            core::mem::size_of::<Castle64Game>()
        );
    }

    /// Issue #117: a snapshot loaded by another game (another process: a
    /// crash tail, a cut recording) brings the sim and nothing of the
    /// host's — the loading game keeps its screen, its save policy and its
    /// blob borrows, and plays on to the same hashes.
    #[test]
    fn a_snapshot_brings_the_sim_and_keeps_the_hosts_state() {
        let mut a = Castle64Game::new(Vec2::new(320.0, 240.0)).with_saves();
        let mut au = audio();
        let mut run = InputState::default();
        run.stick = Vec2::new(0.3, 1.0);
        for _ in 0..90 {
            a.update(&run, &mut au, DT);
        }
        assert!(a.portable_state() && a.saves.on);
        let mut buf = std::vec![0u8; a.state_size()];
        let n = a.save_state(&mut buf).unwrap();
        // What the loading process has of its own.
        let mut b = Castle64Game::new(Vec2::new(400.0, 240.0));
        b.access.text_scale = 150;
        assert!(b.load_state(&buf[..n]));
        assert_eq!(b.state_hash(), a.state_hash());
        assert_eq!(b.screen, Vec2::new(400.0, 240.0), "the host's screen");
        assert!(
            !b.saves.on,
            "a replay never takes the live run's save policy"
        );
        assert_eq!(b.access.text_scale, 150, "the player's own settings");
        for _ in 0..60 {
            a.update(&run, &mut au, DT);
            b.update(&run, &mut au, DT);
        }
        assert_eq!(b.state_hash(), a.state_hash(), "the sims go on together");
    }

    struct CountAudio {
        sounds: usize,
        music: usize,
    }
    impl Audio for CountAudio {
        fn play_sound(&mut self, _: SoundId) {
            self.sounds += 1;
        }
        fn play_music(&mut self, _: MusicId, _: bool) {
            self.music += 1;
        }
        fn stop_music(&mut self) {}
        fn set_master_volume(&mut self, _: f32) {}
    }

    fn audio() -> CountAudio {
        CountAudio {
            sounds: 0,
            music: 0,
        }
    }

    fn game() -> Castle64Game {
        Castle64Game::new(Vec2::new(320.0, 240.0))
    }

    fn held(button: Button) -> InputState {
        let mut s = InputState::default();
        s.set(button, true);
        s
    }

    const DT: f32 = 1.0 / 60.0;

    fn settle(g: &mut Castle64Game, a: &mut CountAudio) {
        for _ in 0..60 {
            g.update(&InputState::default(), a, DT);
        }
    }

    #[test]
    fn spawns_and_settles_on_the_ground() {
        let mut g = game();
        let mut a = audio();
        settle(&mut g, &mut a);
        assert!(g.on_ground);
        // Chão do hub tem topo em y=0; centro do player a meia altura.
        assert!((g.pos.y - PLAYER_HALF.y).abs() < 1e-3, "y = {}", g.pos.y);
        assert_eq!(g.vel.y, 0.0);
    }

    #[test]
    fn dpad_up_walks_toward_the_castle() {
        let mut g = game();
        let mut a = audio();
        settle(&mut g, &mut a);
        let z0 = g.pos.z;
        for _ in 0..60 {
            g.update(&held(Button::DpadUp), &mut a, DT);
        }
        // Câmera inicial ao sul: "para frente" = +Z (rumo ao castelo).
        assert!(g.pos.z > z0 + 3.0, "andou só {}", g.pos.z - z0);
    }

    #[test]
    fn jumps_and_lands_back() {
        let mut g = game();
        let mut a = audio();
        settle(&mut g, &mut a);
        let ground_y = g.pos.y;
        // Segura A na subida (pulo variável: soltar cedo corta a altura).
        for _ in 0..14 {
            g.update(&held(Button::A), &mut a, DT);
        }
        assert!(g.pos.y > ground_y);
        let mut peak = ground_y;
        let mut landed = false;
        for _ in 0..180 {
            g.update(&InputState::default(), &mut a, DT);
            peak = peak.max(g.pos.y);
            if g.on_ground {
                landed = true;
                break;
            }
        }
        assert!(peak > ground_y + 1.0, "subiu só até {peak}");
        assert!(landed);
        assert!((g.pos.y - ground_y).abs() < 1e-3);
    }

    #[test]
    fn collects_a_coin_on_the_path() {
        let mut g = game();
        let mut a = audio();
        settle(&mut g, &mut a);
        // Moeda em (0, 0.6, -4): direto no caminho do spawn ao castelo.
        for _ in 0..240 {
            g.update(&held(Button::DpadUp), &mut a, DT);
            if g.total_coins() > 0 {
                break;
            }
        }
        assert_eq!(g.total_coins(), 1);
    }

    /// A platform with castle64's achievements table (as the bake writes it
    /// from `assets/achievements.ron`) and the services every backend holds.
    struct ServicesHost {
        blob: &'static [u8],
        services: trino_core::HostedServices,
    }

    impl Platform for ServicesHost {
        fn now_micros(&self) -> u64 {
            0
        }
        fn log(&self, _: &str) {}
        fn blob(&self, id: trino_core::BlobId) -> Option<&'static [u8]> {
            (id == trino_core::services::table::BLOB).then_some(self.blob)
        }
        fn services(&self) -> Option<&trino_core::HostedServices> {
            Some(&self.services)
        }
        fn services_mut(&mut self) -> Option<&mut trino_core::HostedServices> {
            Some(&mut self.services)
        }
    }

    fn services_host() -> ServicesHost {
        use trino_core::services::table::{self, AchievementRecord, StatRecord};
        let a = |api, stat| AchievementRecord {
            api,
            name: "n",
            description: "d",
            icon: 0,
            hidden: false,
            stat,
        };
        let ach = [
            a("FIRST_COIN", None),
            a("COINS_25", Some((0, 25))),
            a("FIRST_STAR", None),
            a("ALL_STARS", Some((1, 4))),
            a("BOAR_STOMP", None),
        ];
        let s = |api, max| StatRecord {
            api,
            min: 0,
            max,
            increment_only: true,
        };
        let stats = [s("COINS", 9999), s("STARS", 4)];
        let mut blob = vec![0u8; table::encoded_len(&ach, &stats, &[])];
        table::encode(&ach, &stats, &[], &mut blob).unwrap();
        ServicesHost {
            blob: Box::leak(blob.into_boxed_slice()),
            services: trino_core::HostedServices::new(trino_core::ServiceBackend::Session),
        }
    }

    /// A console as castle64's save sees it (issue #121): the achievements'
    /// table, session services and an in-memory save medium.
    struct SaveHost {
        host: ServicesHost,
        save: Vec<u8>,
        writes: u32,
        status: trino_core::SaveStatus,
        logs: core::cell::RefCell<Vec<String>>,
    }

    impl Platform for SaveHost {
        fn now_micros(&self) -> u64 {
            0
        }
        fn log(&self, msg: &str) {
            self.logs.borrow_mut().push(msg.to_string());
        }
        fn blob(&self, id: trino_core::BlobId) -> Option<&'static [u8]> {
            self.host.blob(id)
        }
        fn services(&self) -> Option<&trino_core::HostedServices> {
            Some(&self.host.services)
        }
        fn services_mut(&mut self) -> Option<&mut trino_core::HostedServices> {
            Some(&mut self.host.services)
        }
        fn save_capacity(&self) -> usize {
            2032
        }
        fn save_read(&mut self, buf: &mut [u8]) -> Result<usize, trino_core::SaveError> {
            let n = self.save.len().min(buf.len());
            buf[..n].copy_from_slice(&self.save[..n]);
            Ok(n)
        }
        fn save_write(&mut self, data: &[u8]) -> Result<(), trino_core::SaveError> {
            self.save = data.to_vec();
            self.writes += 1;
            Ok(())
        }
        fn save_status(&self) -> trino_core::SaveStatus {
            self.status
        }
    }

    fn save_host(save: Vec<u8>) -> SaveHost {
        SaveHost {
            host: services_host(),
            save,
            writes: 0,
            status: trino_core::SaveStatus::Ok,
            logs: core::cell::RefCell::new(Vec::new()),
        }
    }

    fn frame(g: &mut Castle64Game, p: &mut dyn Platform) {
        let mut a = CountAudio {
            sounds: 0,
            music: 0,
        };
        g.update_with(p, &InputState::default(), &mut a, 1.0 / 60.0);
    }

    /// Issue #121: castle64's progress and achievements survive a restart
    /// (a console keeps the achievements only in the game's save), in a
    /// versioned save.
    #[test]
    fn the_progress_survives_a_restart() {
        let screen = Vec2::new(320.0, 240.0);
        let mut p = save_host(Vec::new());
        let mut g = Castle64Game::new(screen).with_saves();
        frame(&mut g, &mut p);
        assert_eq!(p.writes, 0, "nothing to save yet");
        g.stars = 0b101;
        g.coins_taken[1] = 0b1011;
        g.stomps = 2;
        frame(&mut g, &mut p);
        frame(&mut g, &mut p);
        assert_eq!(p.writes, 1, "one write per change");
        assert_eq!(
            trino_core::save::split_version(&p.save).0,
            progress::VERSION
        );
        assert!(p.achievements().is_unlocked(0), "FIRST_COIN");
        // A new boot on the same medium, its session achievements empty.
        let mut q = save_host(p.save.clone());
        assert!(!q.achievements().is_unlocked(0));
        let mut h = Castle64Game::new(screen).with_saves();
        frame(&mut h, &mut q);
        assert_eq!(h.progress(), g.progress());
        assert_eq!(h.save_status(), trino_core::SaveStatus::Ok);
        assert!(q.achievements().is_unlocked(0), "restored from the save");
        assert!(q.achievements().is_unlocked(2), "FIRST_STAR");
        assert_eq!(q.writes, 0, "loading writes nothing");
    }

    /// Tests, self-tests and replays never touch the player's save: saves
    /// are off unless the host turns them on, and `reset` turns them off.
    #[test]
    fn saves_are_off_unless_the_host_asks() {
        let screen = Vec2::new(320.0, 240.0);
        let mut p = save_host(Vec::new());
        let mut g = Castle64Game::new(screen);
        g.stars = 1;
        frame(&mut g, &mut p);
        assert_eq!(
            (p.writes, g.save_status()),
            (0, trino_core::SaveStatus::Unknown)
        );
        let mut g = Castle64Game::new(screen).with_saves();
        frame(&mut g, &mut p);
        g.reset();
        g.stars = 1;
        frame(&mut g, &mut p);
        assert_eq!(p.writes, 0, "a replay starts from reset");
    }

    /// An untagged save (version 0: castle64 never wrote one) starts over;
    /// a newer version's save is never overwritten.
    #[test]
    fn foreign_and_newer_saves() {
        let screen = Vec2::new(320.0, 240.0);
        let mut p = save_host(b"trino-save-v1".to_vec());
        let mut g = Castle64Game::new(screen).with_saves();
        frame(&mut g, &mut p);
        assert_eq!(g.stars, 0);
        g.stars = 1;
        frame(&mut g, &mut p);
        assert_eq!(p.writes, 1, "replaced by the first progress");
        let mut newer = [0u8; 16];
        let k = trino_core::save::write_versioned(progress::VERSION + 1, b"future", &mut newer)
            .unwrap();
        let mut p = save_host(newer[..k].to_vec());
        let mut g = Castle64Game::new(screen).with_saves();
        frame(&mut g, &mut p);
        g.stars = 1;
        frame(&mut g, &mut p);
        assert_eq!(p.writes, 0);
        assert_eq!(p.save, newer[..k]);

        // Unsupported host container version ("T3" v2): logs and blocks saving
        // even when no bytes could be decoded.
        let mut p = save_host(Vec::new());
        p.status = trino_core::SaveStatus::UnsupportedVersion;
        let mut g = Castle64Game::new(screen).with_saves();
        frame(&mut g, &mut p);
        g.stars = 1;
        frame(&mut g, &mut p);
        assert_eq!(p.writes, 0, "unsupported version must not be overwritten");
        assert!(
            p.logs
                .borrow()
                .iter()
                .any(|m| m.contains("newer version: not saving")),
            "expected log message on UnsupportedVersion"
        );
    }

    /// A coin reports the stat and unlocks FIRST_COIN once, with one popup;
    /// Y opens the list (the game waits), B closes it.
    #[test]
    fn a_coin_unlocks_an_achievement_and_y_opens_the_list() {
        let mut g = game();
        let mut a = audio();
        let mut host = services_host();
        settle(&mut g, &mut a);
        for _ in 0..240 {
            g.update_with(&mut host, &held(Button::DpadUp), &mut a, DT);
            if g.total_coins() > 0 {
                break;
            }
        }
        assert!(host.is_unlocked(ACH_FIRST_COIN));
        assert_eq!(host.stat(STAT_COINS), 1);
        assert_eq!(g.toast.current(), Some(0), "the popup shows it");
        assert!(!host.is_unlocked(ACH_FIRST_STAR));
        let press = |b: Button| {
            let mut s = InputState::default();
            s.set(b, true);
            s
        };
        g.update_with(&mut host, &InputState::default(), &mut a, DT);
        g.update_with(&mut host, &press(Button::Y), &mut a, DT);
        assert!(g.achievement_list.is_some());
        let pos = g.pos;
        g.update_with(&mut host, &held(Button::DpadUp), &mut a, DT);
        assert_eq!(g.pos, pos, "the game waits under the list");
        g.update_with(&mut host, &InputState::default(), &mut a, DT);
        g.update_with(&mut host, &press(Button::B), &mut a, DT);
        assert!(g.achievement_list.is_none());
    }

    #[test]
    fn green_door_teleports_to_green_hills() {
        let mut g = game();
        let mut a = audio();
        settle(&mut g, &mut a);
        // Porta verde em (-12.5, 0, 0): mirar do spawn direto na porta.
        for _ in 0..900 {
            let mut s = InputState::default();
            s.stick = Vec2::new(-0.78, 0.62);
            g.update(&s, &mut a, DT);
            if g.level == 1 {
                break;
            }
        }
        assert_eq!(g.level, 1, "não entrou na porta verde (pos {:?})", g.pos);
    }

    #[test]
    fn locked_door_blocks_until_stars() {
        let mut g = game();
        let mut a = audio();
        settle(&mut g, &mut a);
        // Porta vermelha precisa de 1 estrela: mirar nela não entra.
        for _ in 0..900 {
            let mut s = InputState::default();
            s.stick = Vec2::new(0.78, 0.62);
            g.update(&s, &mut a, DT);
        }
        assert_eq!(g.level, 0, "porta trancada deixou passar");
        // Com uma estrela, abre.
        g.goto_level(0);
        g.stars = 1 << 1;
        let mut a = audio();
        settle(&mut g, &mut a);
        for _ in 0..900 {
            let mut s = InputState::default();
            s.stick = Vec2::new(0.78, 0.62);
            g.update(&s, &mut a, DT);
            if g.level == 2 {
                break;
            }
        }
        assert_eq!(g.level, 2, "porta destrancada não abriu (pos {:?})", g.pos);
    }

    #[test]
    fn lava_respawns_the_player() {
        let mut g = game();
        let mut a = audio();
        g.goto_level(2);
        settle(&mut g, &mut a);
        // Anda para trás da plataforma inicial até cair na lava.
        let mut respawned = false;
        for i in 0..900 {
            let mut s = InputState::default();
            s.stick = Vec2::new(0.0, -1.0);
            g.update(&s, &mut a, DT);
            // goto_level zera level_time: detecta o respawn após alguns frames.
            if i > 30 && g.level_time < 2.0 * DT {
                respawned = true;
                break;
            }
        }
        assert!(respawned, "nunca respawnou na lava (pos {:?})", g.pos);
        assert_eq!(g.level, 2);
    }

    #[test]
    fn stomping_kills_the_enemy_and_bounces() {
        let mut g = game();
        let mut a = audio();
        settle(&mut g, &mut a);
        // Queda livre sobre o inimigo, rastreando só o x/z da patrulha.
        g.pos = g.enemies[0].pos + Vec3::new(0.0, 1.5, 0.0);
        g.vel = Vec3::ZERO;
        let mut stomped = false;
        for _ in 0..60 {
            g.pos.x = g.enemies[0].pos.x;
            g.pos.z = g.enemies[0].pos.z;
            g.update(&InputState::default(), &mut a, DT);
            if !g.enemies[0].alive {
                stomped = true;
                break;
            }
        }
        assert!(stomped, "stomp não matou o inimigo");
        assert!(g.vel.y > 0.0, "sem bounce após o stomp");
    }

    #[test]
    fn touching_the_enemy_from_the_side_respawns() {
        let mut g = game();
        let mut a = audio();
        settle(&mut g, &mut a);
        let spawn_z = g.cur().spawn.z;
        // Encosta de lado (mesma altura do inimigo).
        g.pos = g.enemies[0].pos + Vec3::new(0.35, PLAYER_HALF.y - 0.05, 0.0);
        g.vel = Vec3::ZERO;
        for _ in 0..30 {
            g.update(&InputState::default(), &mut a, DT);
            if (g.pos.z - spawn_z).abs() < 0.2 {
                return; // respawnou no spawn do hub
            }
            // Continua colado no inimigo enquanto não respawna.
            g.pos.x = g.enemies[0].pos.x + 0.3;
            g.pos.z = g.enemies[0].pos.z;
            g.pos.y = g.enemies[0].pos.y + PLAYER_HALF.y - 0.05;
        }
        panic!("dano lateral não respawnou o player");
    }

    #[test]
    fn star_returns_to_hub_and_counts() {
        let mut g = game();
        let mut a = audio();
        g.goto_level(1);
        settle(&mut g, &mut a);
        // Teleporta ao lado da estrela de green-hills e encosta.
        let star = LEVELS[1].star.unwrap();
        g.pos = star + Vec3::new(0.0, 0.2, 0.0);
        g.vel = Vec3::ZERO;
        g.update(&InputState::default(), &mut a, DT);
        assert_eq!(g.star_count(), 1);
        assert!(matches!(g.state, State::StarGet(_)));
        // Espera o retorno festivo ao hub.
        for _ in 0..240 {
            g.update(&InputState::default(), &mut a, DT);
        }
        assert_eq!(g.level, 0);
        assert!(matches!(g.state, State::Playing));
    }

    /// E2E da progressão: coleta as 4 estrelas (hub + 3 fases), volta ao hub
    /// a cada StarGet e confirma que a porta dourada do castelo abre o trono.
    #[test]
    fn full_progression_opens_the_gold_door() {
        let mut g = game();
        let mut a = audio();
        for level in [0usize, 1, 2, 3] {
            g.goto_level(level);
            let star = LEVELS[level].star.unwrap();
            g.pos = star;
            g.vel = Vec3::ZERO;
            g.update(&InputState::default(), &mut a, DT);
            assert!(
                matches!(g.state, State::StarGet(_)),
                "estrela do nível {level} não coletou"
            );
            for _ in 0..240 {
                g.update(&InputState::default(), &mut a, DT);
            }
            assert_eq!(g.level, 0, "não voltou ao hub após a estrela {level}");
        }
        assert_eq!(g.star_count(), 4);
        // Porta dourada em (0, 0, 10.6): andar reto do spawn ao castelo.
        for _ in 0..1200 {
            let mut s = InputState::default();
            s.stick = Vec2::new(0.0, 1.0);
            g.update(&s, &mut a, DT);
            if g.level == 4 {
                break;
            }
        }
        assert_eq!(g.level, 4, "porta dourada não abriu (pos {:?})", g.pos);
    }

    #[test]
    fn music_starts_once() {
        let mut g = game();
        let mut a = audio();
        settle(&mut g, &mut a);
        assert_eq!(a.music, 1);
    }

    #[test]
    fn update_is_deterministic() {
        let run = || {
            let mut g = game();
            let mut a = audio();
            for i in 0..900u32 {
                let mut s = InputState::default();
                match (i / 40) % 5 {
                    0 => s.stick = Vec2::new(0.0, 1.0),
                    1 => {
                        s.stick = Vec2::new(0.7, 0.7);
                        s.set(Button::A, true);
                    }
                    2 => s.set(Button::L, true),
                    3 => s.stick = Vec2::new(-1.0, 0.2),
                    _ => {}
                }
                g.update(&s, &mut a, DT);
            }
            (g.pos, g.vel, g.total_coins(), g.on_ground, g.level)
        };
        assert_eq!(run(), run());
    }

    /// Orçamento do N64: nenhum frame pode passar de 4000 triângulos
    /// (Caps::N64.max_tris_per_frame).
    #[test]
    fn every_level_fits_the_n64_tri_budget() {
        struct TriCounter {
            caps: trino_core::Caps,
            tris: u32,
        }
        impl Renderer for TriCounter {
            fn caps(&self) -> &trino_core::Caps {
                &self.caps
            }
            fn begin_frame(&mut self, _: Color) {}
            fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {}
            fn draw_model(&mut self, model: ModelId, _: &Transform3, _: Material, _: &ModelParams) {
                // Contagem por modelo (worst case: tudo visível).
                self.tris += match model {
                    m if m == M_STAR => 10,
                    m if m == M_TORSO => 60,
                    m if m == M_ARM || m == M_LEG => 24,
                    m if m == M_BOAR => 120,
                    m if m == M_DOOR_FRAME => 60,
                    m if m == M_DOOR_CASTLE => 1068,
                    _ => 12,
                };
            }
            fn end_frame(&mut self) {}
        }

        for level in 0..LEVELS.len() {
            let mut g = game();
            g.goto_level(level);
            let mut counter = TriCounter {
                caps: trino_core::Caps::N64,
                tris: 0,
            };
            g.render(&mut counter);
            assert!(
                counter.tris <= trino_core::Caps::N64.max_tris_per_frame,
                "nível {level}: {} tris (> 4000)",
                counter.tris
            );
        }
    }

    /// A touch on the bottom screen's buttons turns the camera (held) and
    /// goes back to the hub (tapped); the same spot touched on the top
    /// screen does nothing (touch routing: `InputState::pointer_on`).
    #[test]
    fn bottom_screen_buttons_turn_the_camera_and_go_to_the_hub() {
        let mut a = audio();
        let touch = |screen: Screen, at: Rect| {
            let mut s = InputState::default();
            s.pointer = Some(at.pos + at.size * 0.5);
            s.pointer_screen = screen.index();
            s.set_pointer_button(PointerButton::Primary, true);
            s
        };
        let mut g = game();
        g.goto_level(1);
        settle(&mut g, &mut a);
        let yaw = g.cam_yaw;
        g.update(&touch(Screen::Top, BTN_CAM_L), &mut a, DT);
        // Released first, so the HUB click below is a fresh press.
        g.update(&InputState::default(), &mut a, DT);
        g.update(&touch(Screen::Top, BTN_HUB), &mut a, DT);
        assert_eq!(g.level, 1, "a top-screen click on HUB is not a tap");
        assert_eq!(g.cam_yaw, yaw, "top-screen clicks are not touch buttons");
        g.update(&InputState::default(), &mut a, DT);
        g.update(&touch(Screen::Bottom, BTN_CAM_L), &mut a, DT);
        assert!(g.cam_yaw > yaw, "held < turns like L");
        let left = g.cam_yaw;
        g.update(&touch(Screen::Bottom, BTN_CAM_R), &mut a, DT);
        assert!(g.cam_yaw < left, "held > turns like R");
        g.update(&InputState::default(), &mut a, DT);
        g.update(&touch(Screen::Bottom, BTN_HUB), &mut a, DT);
        assert_eq!(g.level, 0, "a HUB tap is B");
    }

    /// The bottom-screen panel draws only where `on_screen(Bottom)`
    /// succeeds — with its 3D star and after the top's draws — and adds
    /// nothing on a single screen.
    #[test]
    fn bottom_screen_panel_draws_only_with_a_second_screen() {
        #[derive(Default)]
        struct PerScreen {
            two: bool,
            screen: u8,
            rects: [u32; 2],
            models: [u32; 2],
            texts: [u32; 2],
        }
        impl Renderer for PerScreen {
            fn caps(&self) -> &trino_core::Caps {
                &trino_core::Caps::N3DS
            }
            fn begin_frame(&mut self, _: Color) {
                self.screen = 0;
            }
            fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {}
            fn fill_rect(&mut self, _: Rect, _: Color) {
                self.rects[self.screen as usize] += 1;
            }
            fn draw_text(&mut self, _: FontId, _: Vec2, _: &str, _: &TextParams) {
                self.texts[self.screen as usize] += 1;
            }
            fn draw_model(&mut self, _: ModelId, _: &Transform3, _: Material, _: &ModelParams) {
                self.models[self.screen as usize] += 1;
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
        let mut one = PerScreen::default();
        let mut two = PerScreen {
            two: true,
            ..PerScreen::default()
        };
        let mut g = game();
        g.render(&mut one);
        g.render(&mut two);
        // castle64's top screen has no rectangles: any here would be the
        // panel landing on the only screen.
        assert_eq!(one.rects[0], 0, "no panel drawn over the top screen");
        assert_eq!(two.models[0], one.models[0], "the top is the same");
        assert_eq!(two.texts[0], one.texts[0]);
        assert_eq!(two.models[1], 1, "the spinning 3D star");
        assert!(two.rects[1] > 20, "map + buttons: {}", two.rects[1]);
        assert!(two.texts[1] >= 5, "name, counters, button labels");
    }

    /// O bot JOGA o jogo inteiro com inputs reais: 4 estrelas navegando
    /// cada fase (pulos, movers, inimigos) e entra na porta dourada.
    #[test]
    fn bot_plays_the_whole_game() {
        let mut g = game();
        let mut a = audio();
        let mut b = bot::Bot::new(bot::FULL_RUN);
        let mut frames = 0u32;
        while !b.done() {
            let input = b.drive(&g);
            g.update(&input, &mut a, DT);
            frames += 1;
            assert!(
                b.frames_in_step() < 1800,
                "bot travou no passo {} (pos {:?}, nível {}, estrelas {})",
                b.step_index(),
                g.pos,
                g.level,
                g.star_count()
            );
            assert!(frames < 60 * 60 * 8, "playthrough longo demais");
        }
        assert_eq!(g.star_count(), 4, "não coletou as 4 estrelas");
        assert_eq!(g.level, 4, "não chegou à sala do trono");
        // The controller's options (issue #115) did work on the way.
        assert!(
            g.steps_climbed > 0 && g.snaps > 0,
            "steps {} snaps {}",
            g.steps_climbed,
            g.snaps
        );
        eprintln!(
            "full run: {frames} frames, {} ledges climbed, {} snaps",
            g.steps_climbed, g.snaps
        );
    }

    /// Roteiro reduzido dos consoles: hub → green hills → estrela → hub.
    #[test]
    fn bot_clears_green_hills() {
        let mut g = game();
        let mut a = audio();
        let mut b = bot::Bot::new(bot::GREEN_RUN);
        let mut frames = 0u32;
        while !b.done() {
            let input = b.drive(&g);
            g.update(&input, &mut a, DT);
            frames += 1;
            assert!(
                b.frames_in_step() < 1800,
                "bot travou no passo {} (pos {:?})",
                b.step_index(),
                g.pos
            );
            assert!(frames < 60 * 120, "green hills demorou demais");
        }
        assert_eq!(g.star_count(), 1);
        assert_eq!(g.level, 0);
    }

    #[test]
    fn level_data_fits_the_engine_limits() {
        for l in LEVELS {
            assert!(l.coins.len() <= 32, "{}: moedas demais", l.name);
            assert!(
                l.enemies.len() <= MAX_ENEMIES,
                "{}: inimigos demais",
                l.name
            );
            let solids = l.blocks.len() + l.movers.len() + l.portals.len();
            assert!(solids <= MAX_SOLIDS, "{}: sólidos demais", l.name);
        }
    }

    /// Select opens the Graphics page where the host offers presets (a
    /// PC or Web platform), the game waits under it, B gives it back; a
    /// console's fixed quality never opens it.
    #[test]
    fn select_opens_the_graphics_page_where_the_host_offers_presets() {
        use trino_core::{GpuClass, QualityInfo, QualitySettings, QualitySource};
        struct Hosted(Option<QualityInfo>);
        impl Platform for Hosted {
            fn now_micros(&self) -> u64 {
                0
            }
            fn log(&self, _: &str) {}
            fn quality_info(&self) -> Option<QualityInfo> {
                self.0
            }
        }
        let info = QualityInfo {
            settings: QualitySettings::HIGH,
            scale: 1.0,
            detected: None,
            source: QualitySource::Default,
            gpu: GpuClass::Discrete,
            handheld: false,
            gpu_us: 0,
        };
        let press = |b: Button| {
            let mut s = InputState::default();
            s.set(b, true);
            s
        };
        let mut a = audio();
        for (mut host, opens) in [(Hosted(None), false), (Hosted(Some(info)), true)] {
            let mut g = game();
            settle(&mut g, &mut a);
            g.update_with(&mut host, &press(Button::Select), &mut a, DT);
            assert_eq!(g.graphics.is_open(), opens);
            g.update_with(&mut host, &InputState::default(), &mut a, DT);
            let at = g.pos;
            let mut walk = InputState::default();
            walk.stick = Vec2::new(0.0, 1.0);
            for _ in 0..30 {
                g.update_with(&mut host, &walk, &mut a, DT);
            }
            assert_eq!(g.pos == at, opens, "the game waits under the page");
            if opens {
                g.update_with(&mut host, &press(Button::B), &mut a, DT);
                assert!(!g.graphics.is_open());
                for _ in 0..30 {
                    g.update_with(&mut host, &walk, &mut a, DT);
                }
                assert_ne!(g.pos, at, "and plays again once it closes");
            }
        }
    }

    #[test]
    fn hud_counters_scale_and_stay_on_screen_at_200_percent() {
        use trino_core::Caps;
        struct HudRec {
            texts: Vec<(Rect, String, f32)>,
        }
        impl Renderer for HudRec {
            fn caps(&self) -> &Caps {
                &Caps::N64
            }
            fn begin_frame(&mut self, _: Color) {}
            fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {}
            fn set_camera(&mut self, _: &Camera3) {}
            fn draw_model(&mut self, _: ModelId, _: &Transform3, _: Material, _: &ModelParams) {}
            fn end_frame(&mut self) {}
            fn measure_text(&self, _: FontId, text: &str, scale: f32) -> Vec2 {
                Vec2::new(text.chars().count() as f32 * 7.0 * scale, 10.0 * scale)
            }
            fn draw_text(&mut self, f: FontId, pos: Vec2, text: &str, p: &TextParams) {
                let sz = self.measure_text(f, text, p.scale);
                let x = match p.align {
                    TextAlign::Left => pos.x,
                    TextAlign::Center => pos.x - sz.x * 0.5,
                    TextAlign::Right => pos.x - sz.x,
                };
                self.texts
                    .push((Rect::new(x, pos.y, sz.x, sz.y), text.into(), p.scale));
            }
        }
        let mut g = game();
        let mut r100 = HudRec { texts: Vec::new() };
        g.render(&mut r100);
        g.access.text_scale = 200;
        let mut r200 = HudRec { texts: Vec::new() };
        g.render(&mut r200);
        assert!(r200.texts[0].2 > r100.texts[0].2, "HUD text must scale up");
        for (rc, txt, _) in &r200.texts {
            assert!(
                rc.pos.x >= 0.0
                    && rc.pos.y >= 0.0
                    && rc.pos.x + rc.size.x <= g.screen.x
                    && rc.pos.y + rc.size.y <= g.screen.y,
                "{txt:?} at {rc:?} off screen {:?}",
                g.screen
            );
        }
    }
}
