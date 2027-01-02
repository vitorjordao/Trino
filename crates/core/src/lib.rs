//! # trino-core
//!
//! Platform-agnostic contracts for the Trino engine.
//!
//! Everything a game or a platform backend needs to talk to each other lives
//! here: math primitives, asset handles, the [`render::Renderer`],
//! [`audio::Audio`], [`input`] and [`platform::Platform`] traits, and the
//! per-console capability tables in [`caps`].
//!
//! ## Rules
//!
//! - `no_std`, zero dependencies. This crate compiles for N64 (MIPS bare
//!   metal), 3DS (armv6k) and PC without change.
//! - Nothing from libdragon, ctru, wgpu or any other backend may leak into
//!   these types. Backends implement the traits; games consume them.
//! - The N64 is the design ceiling: if a feature cannot be expressed on N64
//!   hardware, it does not get a trait method here.

#![cfg_attr(not(test), no_std)]

pub mod access;
pub mod actions;
pub mod anim;
pub mod ao;
pub mod asset;
pub mod atmosphere;
pub mod audio;
pub mod bundle;
pub mod caps;
pub mod clock;
pub mod collide;
pub mod cursor;
pub mod curve;
pub mod debug_view;
pub mod density;
pub mod determinism;
pub mod door;
pub mod dynamic_mesh;
pub mod entity;
pub mod fixed_step;
pub mod foliage;
pub mod frame_time;
pub mod game;
pub mod gradient;
pub mod group;
pub mod i18n;
pub mod image;
pub mod impostor;
pub mod input;
pub mod lamp_shadow;
pub mod layers;
pub mod light;
pub mod liquid;
pub mod lit;
pub mod lockstep;
pub mod lz4;
pub mod math;
pub mod math3d;
pub mod mem;
pub mod memo;
pub mod mip;
pub mod netpad;
pub mod options;
pub mod pad;
pub mod paint;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub mod palette;
pub mod particles;
pub mod path;
pub mod perf;
pub mod physics;
pub mod platform;
pub mod play_link;
pub mod players;
pub mod post;
pub mod precompile;
pub mod props;
pub mod quality;
pub mod reflection;
pub mod render;
pub mod render3d;
pub mod replay;
pub mod ribbon;
pub mod rng;
pub mod rumble;
pub mod runtime_texture;
pub mod save;
pub mod scalar;
pub mod scene;
pub mod scene_light;
pub mod scene_table;
pub mod services;
pub mod shadow;
pub mod shadow_cascades;
pub mod sky_table;
pub mod snapshot;
pub mod sprite_alpha;
pub mod stereo;
pub mod story;
pub mod surface;
pub mod surface_set;
pub mod target;
pub mod texel_density;
pub mod text;
pub mod threads;
pub mod tilemap;
pub mod toon;
pub mod touch;
pub mod trace;
mod trig;
pub mod tuning;
pub mod ui;
pub mod url;
pub mod version;
pub mod vis;
pub mod voices;
pub mod vorbis;
pub mod water;
pub mod wind;

pub use access::{
    AccessBlob, AccessData, AccessSettings, CameraFx, CaptionMode, CaptionPlace, CaptionStyle,
    Captions, CvdMode, FlashMonitor, HoldToggle, HostedAccess, Outline, ScreenFlash,
};
pub use actions::{ActionBinding, ActionMap, pressed_button, pressed_key};
pub use anim::face::{Expr, ExprId, Face, FaceBlob, FaceRig, FaceTier, Vowel};
pub use anim::{AnimEvent, AnimGraph, AnimGraphInstance, EventBuf, EventId, GraphBlob, RootDelta};
pub use ao::{AmbientOcclusion, AoQuality, AoTier};
pub use asset::asset_id;
pub use atmosphere::Atmosphere;

pub use audio::{
    Ambience, Audio, AudioFeatures, AudioStats, Bus, BusFilter, BusMixer, BusSet, BusSettings,
    DuckRule, Listener, MAX_DUCK_RULES, MAX_MUSIC_LAYERS, MixerConfig, MusicId, PITCH_MAX,
    PITCH_MIN, PITCH_WIDE_MAX, PITCH_WIDE_MIN, SoundBlob, SoundCodec, SoundId, SoundParams,
    SoundSource, VoiceId, clamp_pitch, clamp_pitch_within, spatialize,
};
pub use caps::{Caps, CapsError, Family, HwTier, TexelFormat};
pub use clock::{Civil, PinnedClock};
pub use collide::{MoveResult, move_and_collide};
pub use cursor::{CursorAction, CursorMode, HostedCursor, LockAction};
pub use curve::{Curve, CurveError, CurveKey, Wrap};
pub use debug_view::{DebugProbe, DebugView, LodTag};
pub use door::{Door, DoorDef, DoorEvent, DoorState};
pub use dynamic_mesh::{DynVertex, DynamicMesh, DynamicMeshError, KeptMesh, smooth_normals};
pub use entity::{Entity, EntityId, EntityStore};
pub use fixed_step::{FixedStep, Steps};
pub use game::Game;
pub use gradient::{AlphaKey, ColorKey, Gradient, GradientMode};
pub use group::{GroupHolder, GroupId, GroupTable, LoadState, MemoryReport};
pub use i18n::{Arg, LangId, LangTag, Localizer, StrKey};
pub use image::RgbaImage;
pub use impostor::Impostor;
pub use input::{Button, Input, InputState, Key, KeySet, PointerButton, PointerLatch};
pub use lamp_shadow::LightShadow;
pub use layers::{LayerBlend, LayersId, Projection, SurfaceLayer, SurfaceLayers};
pub use light::{
    GroundPool, LightKind, LightList, LightTier, LocalLight, MAX_LOCAL_LIGHTS, MAX_VERTEX_LIGHTS,
    ground_pool,
};
pub use liquid::{
    Cut, Liquid, LiquidFoam, LiquidPlane, LiquidRead, LiquidStreaks, LiquidSurface, LiquidSwirl,
    LiquidWave,
};
pub use math::{Color, Rect, Vec2, Vec3};
pub use math3d::{EulerOrder, Mat34, Quat};
pub use netpad::{NET_INPUT_LEN, NET_PAD_LEN, NetExtras, NetInput, NetPad};
pub use options::{GraphicsOptions, OptionsEvent, OptionsRow, OptionsStyle};
pub use pad::{GlyphShape, PadFamily, PadGlyph, PadSlot};
pub use particles::{Effect, Emitter, ParticleLook, ParticleSystem};
pub use physics::{
    Aabb, CastShape, Collider, LAYER_ALL, Shape, ShapeHit, Solid, StaticWorld, TriggerEvent,
    TriggerPhase, TriggerTracker, World,
};
pub use platform::{
    BindDevice, BlobId, DisplayInfo, DisplaySettings, GamepadStatus, InputInfo, Platform,
    SaveError, SaveFault, SaveStatus,
};
pub use play_link::{PlayLink, PlayStart, StartPoint};
pub use players::{
    DeviceId, DeviceKind, HostedPlayers, InputDevice, Join, JoinEvent, MAX_DEVICES, MAX_PLAYERS,
    PlayerSetup, PlayersInput, PlayersRequest, Seats, first_seat,
};
pub use post::{
    Bloom, Glow, GlowMode, Lut, LutError, LutId, PostSettings, PostTier, ScenePrecision, SpeedBlur,
    Tonemap, draw_glow,
};
pub use precompile::{LinearPasses, PrecompileMode, PrecompileRequest, PrecompileStatus};
pub use props::{
    NO_NODE, PropCurve, PropFields, PropKind, PropList, PropValue, Props, PropsError, PropsSection,
};
pub use quality::{
    AoSetting, DynRes, FrameLimit, GpuClass, PostSetting, PresetTable, QualityInfo, QualityPreset,
    QualitySettings, QualitySource, ShadowSetting, SurfaceSetting,
};
pub use render::{
    AnimBlend, AnimRef, BillboardParams, Blend, ClipId, DetailTexture, FontId, FrameStats,
    GlyphPose, Instance, LodFade, Material, MaterialId, ModelId, ModelParams, Palette, Renderer,
    Screen, Shading, SpriteId, SpriteParams, SubmeshSurface, TexFilter, TextAlign, TextFx,
    TextOutline, TextParams, Transform3, Vertex2d, preload_model,
};
pub use render3d::{
    Camera3, ClipInfo, DEFAULT_LIGHT, Fog, Light, MAX_CONSOLE_WEIGHTS, MAX_JOINTS, MAX_JOINTS_WIDE,
    MAX_SKIN_WEIGHTS, MAX_SUBMESHES, Marker, Mesh, MeshError, MeshLayout, NO_MATERIAL, POSE_JOINTS,
    PcGpuReject, Rim, RspReject, ScreenTri, Submesh, SurfaceScratch, SurfaceVert, TnlContext,
    TnlScratch, TnlStats, tessellate, tessellate_surface, tessellate_with,
};
pub use replay::{Recorder, Replay, ReplayError, StateHasher};
pub use ribbon::{
    Alignment, Along, RibbonError, RibbonStyle, RibbonWriter, Rope, RopeConfig, Strand, Trail,
    TrailConfig, UvMode,
};
pub use rng::Rng;
pub use rumble::{DutyCycle, HostedRumble, Rumble, RumbleSupport};
pub use runtime_texture::{TextureImage, TextureRefused, TextureWrite};
pub use scene::{
    BakedScene, LodLevel, LodPick, LodState, LodStates, Lods, NODE_SURFACES_BYTES, NodeAccess,
    NodeOpts, NodeOutline, NodeView, SceneNode, SubmeshSurfaces, Tags, node_access, node_surfaces,
};
pub use scene_light::{
    LampShadow, LightPicker, LightSource, LightView, SceneLight, SceneLights, node_lights,
};
pub use scene_table::{
    SceneCamera, SceneCameras, SceneEffect, SceneEffects, SceneRecord, SceneTable,
};
pub use services::{
    AchievementId, AchievementInfo, AchievementList, AchievementState, AchievementTable,
    AchievementToast, CrashConsent, CrashReports, HostedServices, OverlayStyle, Presence,
    ServiceBackend, ServicesInfo, StatId,
};
pub use shadow::{
    MAX_SHADOW_PLANES, ShadowCast, ShadowFrame, ShadowPlane, ShadowSettings, ShadowStats,
    ShadowTier,
};
pub use sprite_alpha::SpriteAlpha;
pub use stereo::{
    Eye, LayerDepth, StereoFrame, StereoGovernor, StereoMono, StereoPolicy, StereoSettings,
    StereoStats,
};
pub use surface::{DrawFlags, EmissiveStrength, UvScroll};
pub use surface_set::{NO_MAP, PaletteId, PaletteRef, Parallax, Surface, SurfaceMaps, SurfaceSets};
pub use target::RenderTarget;
pub use text::{BitmapFont, GlyphIndex, PlacedGlyph, TextBuf};
pub use threads::ThreadSetting;
pub use tilemap::{TILE_SIZE, Tilemap, TilemapError};
pub use toon::{HullOutline, OutlineWidth, Ramp, RampBias, ToonSurface};
pub use touch::{
    MAX_TOUCHES, PointerSource, TOUCH_CAPACITY, Touch, TouchPhase, TouchPoint, TouchTracker,
};
pub use ui::{Insets, Slots, Ui, UiCore, UiEnv, UiEvent, UiEvents, UiScreen, UiStats};
pub use url::OpenUrlError;
pub use version::BuildInfo;
pub use vis::{CellEnv, CellGroups, Cells, MAX_CELLS, NO_CELL, Portal, VisFlags, VisVolume};
pub use voices::{Doppler, PoolStats, PoolVoice, SoundEmitter, VoicePool};
pub use water::{MAX_RIPPLES, Ripple, RippleBuffer, Water, WaterState, WaterTier};
