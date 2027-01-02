//! Scene and Game views: the scene rendered through the **real PC backend**
//! (`PcRenderer`) into an offscreen texture on eframe's own wgpu device,
//! plus egui overlays (grid labels, selection boxes, markers, gizmo).
//!
//! - **Scene view**: free orbit camera, rendered at the panel's pixel size
//!   (crisp), with a fading ground grid and editing helpers.
//! - **Game view**: the scene's own camera at the console-simulation
//!   resolution and look (N64 dither, 3DS bilinear), sprites included.
//!
//! Views re-render only when something they show changed (content
//! revision, camera, size, assets, animation) — an idle editor costs nothing.
//! The texture is re-registered only when the framebuffer size changes
//! (re-registering per frame is the classic egui-wgpu leak).

use std::ops::Range;
use std::time::Instant;

use eframe::egui::{
    self, Color32, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use eframe::egui_wgpu::RenderState;
use trino_asset_pipeline::MeshData;
use trino_asset_pipeline::particles::ParticlesDef;
use trino_core::foliage::{Foliage, FoliageView};
use trino_core::{
    Color, DebugView, Fog, HwTier, Light, LodPick, Material, ModelId, ModelParams, QualityPreset,
    QualitySettings, Renderer, Shading, SpriteId, SpriteParams, Vec2 as TVec2, Vec3,
};
use trino_platform_pc::renderer::{MemoryPolicy, MeshUpload};
use trino_platform_pc::{AoView, PcRenderer, PostView, ShadowView, SimProfile, StereoView};
use trino_scene::{DrawItem, Resolved, Scene, Target, Transform};

use crate::carried::{self, Effects, Through};
use crate::gizmo::{self, AxisEvent, OrbitCam, Proj, RenderCam};
use crate::index::{self, Index};
use crate::overlay::{Frame, Into, Items, Overlay};
use crate::play::PlaySession;
use crate::project::Project;
use crate::theme::{self, c, icon};
use crate::tools::gizmo::{GizmoMode, Handle};
use crate::tools::handle;
use crate::tools::knobs::{self, Mouse, across};
use crate::tools::prop_gizmo;
use crate::tools::volume;
use crate::tools::wire::Wire;
use crate::tools::{Look, Tools};

mod choice;
mod picking;
mod surface_view;

pub use choice::ViewChoice;
use surface_view::surface_menu;
pub use surface_view::{Reading, Space, SurfaceView, show_legend, surface_button};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewKind {
    Scene,
    Game,
}

/// The Game view's canvas when it simulates a browser (`SimProfile::Web`,
/// issue #47): a page of a fixed size, or the panel itself like a canvas
/// that fills its page. The picture is what the browser renders there:
/// the canvas over the auto pixel scale (`sim::native_internal`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WebCanvas {
    /// The panel's own size (a canvas that fills a resizable page).
    #[default]
    Responsive,
    Hd720,
    Hd1080,
}

impl WebCanvas {
    pub const ALL: [WebCanvas; 3] = [WebCanvas::Responsive, WebCanvas::Hd720, WebCanvas::Hd1080];

    pub fn label(self) -> &'static str {
        match self {
            WebCanvas::Responsive => "Responsive",
            WebCanvas::Hd720 => "1280×720",
            WebCanvas::Hd1080 => "1920×1080",
        }
    }

    /// `responsive`, `720`, `1080` (`TRINO_EDITOR_WEB_CANVAS`).
    pub fn parse(s: &str) -> Option<WebCanvas> {
        match s {
            "responsive" => Some(WebCanvas::Responsive),
            "720" | "720p" => Some(WebCanvas::Hd720),
            "1080" | "1080p" => Some(WebCanvas::Hd1080),
            _ => None,
        }
    }

    /// The picture a browser renders for this canvas (`panel`: the
    /// responsive canvas's device pixels).
    pub fn picture(self, panel: (u32, u32)) -> (u32, u32) {
        let output = match self {
            WebCanvas::Responsive => panel,
            WebCanvas::Hd720 => (1280, 720),
            WebCanvas::Hd1080 => (1920, 1080),
        };
        let (w, h, _) = trino_platform_pc::sim::native_internal(output, 0);
        (w, h)
    }
}

/// What can be dragged from the Assets panel onto a view.
#[derive(Clone, Debug)]
pub enum AssetPayload {
    Model(String),
    Prefab(String),
    Sprite(String),
    /// Goes on the model it is dropped on (issue #336).
    Material(String),
    /// A particle effect (issue #339).
    Effect(String),
}

impl AssetPayload {
    pub fn label(&self) -> &str {
        match self {
            AssetPayload::Model(s)
            | AssetPayload::Prefab(s)
            | AssetPayload::Sprite(s)
            | AssetPayload::Material(s)
            | AssetPayload::Effect(s) => s,
        }
    }
}

/// A decal material dropped on a surface.
pub(crate) struct DecalDrop {
    pub entity: trino_scene::Entity,
    /// The draw item it lands on.
    pub on: String,
    /// The entity that has to become `static` for it to show.
    pub make_static: Option<Vec<usize>>,
}

/// What of a view's picture is under a point.
struct SurfaceHit<'a> {
    /// Along the ray, in its own length.
    distance: f32,
    sub: usize,
    submeshes: usize,
    item: &'a trino_scene::DrawItem,
    /// Its own model is what is drawn there, not a LOD level.
    own: bool,
    impostor: bool,
    /// Out of the face, toward the camera.
    normal: Vec3,
}

pub struct ViewInput<'a> {
    pub scene: &'a Scene,
    /// The strokes no paint file holds yet (issue #372).
    pub kept: &'a [crate::tools::brush::PaintedFile],
    pub resolved: &'a Resolved,
    /// The scene's products (issue #381), drawn over `resolved`.
    pub products: Option<&'a crate::products::Overlay>,
    pub project: &'a Project,
    pub selected: Option<&'a [usize]>,
    /// What there is to look up in `resolved`, and what is selected of it.
    pub index: &'a Index,
    /// The other selected entities (`index` has the items of them all).
    pub extra: &'a [Vec<usize>],
    /// Bumped by the app on any content change.
    pub rev: u64,
    /// Raised by an edit, a reload or another asset, not by what only plays.
    pub scene_rev: u64,
    /// The content `resolved` is of.
    pub content: crate::kept::Content,
    /// The doors shown open (View menu, a portal's Inspector).
    pub doors: &'a crate::interior::DoorPreview,
    pub animate: bool,
    /// Inspector › LOD › Preview: draw this entity's LOD as if the camera
    /// were this far away (both views), to see each switch live.
    pub lod_preview: Option<(&'a [usize], f32)>,
    /// The scene's frame on every target, the tiers too (Game view HUD).
    pub budgets: Option<&'a crate::budget::Budgets>,
    /// Each sprite's N64 TMEM bytes (the HUD's water lines).
    pub tmem: Option<&'a std::collections::BTreeMap<u32, Option<u32>>>,
    /// The water clock and ripples (`Renderer::set_water`).
    pub water: (f32, &'a [trino_core::Ripple]),
    /// The project's audio per platform (the Game view HUD's audio line).
    pub audio: Option<&'a crate::audio::Totals>,
    /// The project's quality presets (the Game view's preset picker).
    pub quality: Option<&'a trino_core::PresetTable>,
    /// The asset memory plans per console tier (the HUD's assets RAM line,
    /// issue #56), with the groups the level asks for, its parts' too.
    pub memory: Option<(
        &'a [trino_asset_pipeline::memory::MemoryPlan],
        std::borrow::Cow<'a, [String]>,
    )>,
    /// The Game view previews stereo (issue #63): the Scene view shows the
    /// convergence plane even when the scene sets no stereo of its own.
    pub stereo_preview: bool,
    /// The platforms the project ships on (the HUD's lines).
    pub ships: crate::budget::Ships,
    /// The scene's file (the consoles' bake grades it when the manifest
    /// says `bake_grading`: the Game view previews that, issue #64).
    pub scene_path: &'a std::path::Path,
    /// The cells whose physics is loaded (issue #115, bits; Play › Physics
    /// cells, `TRINO_EDITOR_PHYSICS_CELLS`): the Scene view dims the
    /// colliders of the others, as `physics query --cells` leaves them out.
    pub physics_cells: u64,
    /// What the project's props mean (issue #175): the Scene view draws the
    /// selected entities' fields that have a gizmo.
    pub props_schema: Option<&'a trino_scene::schema::PropsSchema>,
    /// `scene` is a prefab's: it has no sun of its own.
    pub prefab: bool,
    /// And one that is a variant: a click takes its parts at once.
    pub variant: bool,
    /// Where the instances with their parts open are, in the scene as it is.
    pub open_at: Vec<Vec<usize>>,
    /// The revision of the selection.
    pub sel_rev: u64,
    /// Whether something shown is in a pose of an animation.
    pub posed: bool,
    /// The project's prefabs and materials.
    pub lib: &'a trino_scene::Library,
    /// The project's particle effects, and whether the entities' play
    /// (issue #339).
    pub particles: &'a std::collections::BTreeMap<String, ParticlesDef>,
    pub effects: bool,
    /// The project's semantic colors and the Accessibility tab's
    /// simulation (issue #96): slot colors in its color-vision mode,
    /// outlines while its high contrast is on.
    pub access: (
        &'a trino_scene::access::PalettesDef,
        trino_core::access::AccessSettings,
    ),
    /// The Kit tab's picked part (issue #370): the box it would go in, as
    /// line segments. A click places it instead of selecting.
    pub kit: Option<&'a [[Vec3; 2]]>,
    /// The audio inspector's caption preview (issue #96): the queue, the
    /// string tables and the language the editor previews in.
    pub captions: Option<(
        &'a crate::access::CaptionPreview,
        &'a trino_scene::i18n::Langs,
        Option<&'a str>,
    )>,
}

/// `item`'s surface under the views' simulation (issue #96): each semantic
/// slot in the simulated color-vision mode (the palettes the editor edits,
/// so a change shows before any bake).
pub fn view_params(
    item: &DrawItem,
    access: &(
        &trino_scene::access::PalettesDef,
        trino_core::access::AccessSettings,
    ),
) -> ModelParams {
    let mut params = item.params;
    if item.semantic_names.iter().any(Option::is_some)
        && let Some(palette) = &mut params.palette
    {
        for (c, n) in palette.iter_mut().zip(&item.semantic_names) {
            if let Some(v) = n.as_deref().and_then(|n| access.0.color(n, access.1.cvd)) {
                *c = v;
            }
        }
    }
    params
}

pub enum ViewAction {
    /// Play here again from the scene's start, recording (issue #67).
    RecordPlay,
    /// A finished recording to save under `recordings/`.
    SaveRecording(Vec<u8>),
    /// Play here again from the scene's start, replaying this file.
    ReplayFile(std::path::PathBuf),
    Select(Option<Vec<usize>>),
    /// Ctrl/Shift+click: add or remove from the selection.
    ToggleSelect(Vec<usize>),
    /// A box select (a left drag over empty space): these become the
    /// selection, or with Shift or Ctrl join it.
    SelectMany(Vec<Vec<usize>>, bool),
    /// Live gizmo edit of the selection (the app's undo coalesces until
    /// release).
    SetTransforms(Vec<(Vec<usize>, Transform)>),
    /// The same, of a collider, a light, a prop or the sun (the Shape tool).
    SetShape(knobs::Edit),
    /// A brush stroke ended: its paint files, and the scene's `paint:` lines,
    /// as one undo step (issue #372).
    Paint(Vec<crate::tools::brush::PaintedFile>),
    /// The session's snap steps become the project's (`assets/editor.ron`).
    SaveSnapSteps,
    Drop(AssetPayload, Vec3),
    /// This material goes on that model.
    PutMaterial(crate::dress::Target, String),
    /// A decal material dropped on a surface: a new projector there, and the
    /// entity to make `static`, where the surface is not.
    AddDecal(Box<trino_scene::Entity>, Option<Vec<usize>>),
    /// It was dropped on something that takes none: why.
    Refused(String),
    ToggleAnimate,
    ToggleEffects,
    /// Look through this camera of the scene, or through none.
    LookThrough(Option<carried::CameraAt>),
    /// The budget HUD's platform lines were clicked: show the Inspector's
    /// platform budget, where each reason lists its entities.
    OpenBudget,
    /// The pointer's ray while a kit's part is picked.
    KitPointer(Vec3, Vec3),
    /// A click there: put the part.
    KitPlace(Vec3, Vec3),
}

pub struct Stats {
    pub items: usize,
    pub tris: usize,
    pub ms: f32,
    /// What the renderer counted for the last frame (budget overlay).
    pub frame: trino_core::FrameStats,
    /// What entities with LOD levels drew (full / light / impostor / cull).
    pub lod: crate::budget::LodCounts,
    /// The screen-space AO ran on the last frame.
    pub ao: bool,
    /// The post stack ran on the last frame (issue #64).
    pub post: bool,
    /// The tier the last frame's shadows drew at (`frame.shadows` counts
    /// them).
    pub shadow_tier: trino_core::ShadowTier,
    /// The lights in the frame (issue #176), for the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub lamps: usize,
    /// The pictures this view drew so far, for the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub renders: u32,
    /// Where the renderer's CPU time went (the Profiler's live row).
    pub times: trino_platform_pc::renderer::PcFrameTimes,
}

pub struct Viewport {
    pub kind: ViewKind,
    render_state: RenderState,
    renderer: Box<PcRenderer>,
    texture: egui::TextureId,
    pub profile: SimProfile,
    /// Game view: the console's hardware tier (issue #54, ADR 0020) — the
    /// N64 with the Expansion Pak, the New 3DS. The look stays the
    /// console's; the renderer's caps and the resolved variants are the
    /// tier's.
    pub tier: HwTier,
    /// Game view, PC and Web profiles: the quality preset it previews
    /// (issue #55; the Quality tab's values) and whether its dynamic
    /// resolution runs. The consoles' presets are fixed.
    pub quality: QualityPreset,
    pub dynres: bool,
    /// The settings the renderer has (`None`: none applied yet).
    quality_applied: Option<QualitySettings>,
    pub cam: OrbitCam,
    pub show_grid: bool,
    /// Draw collider wireframes (world boxes — exactly what the physics
    /// uses): green = solid, yellow = trigger.
    pub show_colliders: bool,
    /// Scene view: the level's lights and the pins, or without them (#415).
    pub choice: ViewChoice,
    collider_marks: Overlay<Body>,
    pin_marks: Overlay<(Vec3, usize)>,
    /// The boxes of the models selected: which, where, and of the active one.
    outlines: Overlay<(ModelId, trino_core::Mat34, bool)>,
    collision: Option<CollisionLine>,
    /// Scene view: the screen-space AO as the scene sets it, forced on
    /// (defaults when the scene has none), off, or the occlusion alone.
    pub ao_view: AoView,
    /// The mode the last render used (a change from the View menu
    /// re-renders).
    ao_rendered: AoView,
    /// Scene view: the shadows at the profile's tier, off, or in the
    /// debug color (every caster's, even with the scene's off).
    pub shadow_view: ShadowView,
    shadow_rendered: ShadowView,
    /// One thing the surfaces are made of in the lit picture's place (issue
    /// #362; `TRINO_EDITOR_VIEW`), what the last frame drew of it, and the
    /// value under the pointer.
    pub surface: SurfaceView,
    surface_rendered: SurfaceView,
    pub surface_drawn: DebugView,
    pub reading: Reading,
    /// Scene and Game views: the picture as a viewer with this color
    /// vision sees it (the Accessibility tab's simulation, issue #60).
    pub cvd_view: trino_core::CvdMode,
    cvd_rendered: trino_core::CvdMode,
    /// Scene and Game views: the players' correction filter for this mode
    /// (the Accessibility tab's preview, issue #64; the native profile and
    /// the Web only).
    pub cvd_filter: trino_core::CvdMode,
    cvd_filter_rendered: trino_core::CvdMode,
    /// Scene view: the post stack as the scene sets it, off, always on or
    /// the bloom alone (issue #64; `TRINO_EDITOR_POST`).
    pub post_view: PostView,
    post_rendered: PostView,
    /// Game view on the 3DS: the stereo preview (issue #63, Off = the
    /// simulated 3D slider down) and the slider under it
    /// (`TRINO_EDITOR_STEREO=<view>[:slider]`).
    pub stereo_view: StereoView,
    pub stereo_slider: f32,
    stereo_rendered: (StereoView, f32),
    /// Scene view: the stereo convergence plane in front of the game
    /// camera, where the scene (or the Game view's preview) has stereo
    /// (View › Convergence plane).
    pub show_convergence: bool,
    /// Game view: the console budget overlay (tris / sprites / texture vs
    /// the selected profile's Caps).
    pub show_budget: bool,
    /// Game view, Web profile: the simulated canvas.
    pub web_canvas: WebCanvas,
    /// Game view: a scene running in the editor (Play ▸ Play here).
    pub play: Option<crate::play::PlaySession>,
    pub gizmo: GizmoMode,
    /// The axes, the pivot, what a drag snaps to, and the drag.
    pub tools: Tools,
    look_rendered: Look,
    effects: Effects,
    /// Scene view: it looks through a camera of the scene.
    through: Option<Through>,
    /// Scene view: the picture of the selected camera, as the last frame had
    /// it (its item and its size), and its texture.
    picture: Option<(usize, (u16, u16))>,
    picture_texture: Option<(egui::TextureId, (u16, u16))>,
    /// The wireframe view's edges, from its first frame on.
    wire: Option<Wire>,
    /// The lines the last frame drew (the wireframe view).
    pub wire_lines: usize,
    uploaded_gen: u64,
    /// The key of the products whose meshes the renderer holds.
    uploaded_products: u64,
    /// The masks it holds, the products' and the brush's.
    masks: Vec<u32>,
    rendered: Option<RenderKey>,
    flash: Option<(Vec<usize>, Instant)>,
    /// Why the last frame was drawn, for a test that expected none.
    #[cfg(test)]
    pub drawn_for: String,
    last_selected: Option<Vec<usize>>,
    grid: ModelId,
    pub stats: Stats,
    /// Pictures of the scene drawn so far.
    #[cfg(test)]
    pub pictures: usize,
    hover: Option<Vec<usize>>,
    /// The click before this one, for a click again at its place to go on to
    /// what is behind.
    taken: Option<picking::Taken>,
    /// The item last found under the pointer, and what it was found by.
    hovered_by: Option<(HoverKey, Option<usize>)>,
    /// The camera of the frame before.
    camera_was: Option<trino_core::Camera3>,
    /// Box select in progress (a left drag over empty space of the Scene
    /// view): start point.
    box_start: Option<Pos2>,
    /// The paint brush (issue #372); the Scene view's.
    pub brush: Box<crate::tools::brush::Brush>,
    /// The frame it was last drawn in.
    drawn: u64,
    /// Delete is held on after it took a point of a path out.
    deleting: bool,
    /// Where the mouse was when a point was taken out, by Delete or by a
    /// click, until it leaves the place or clicks.
    deleted_at: Option<Pos2>,
    /// Flythrough: RMB held on the Scene view (mouselook + WASD/QE).
    fly: bool,
    /// The View (hand) tool, Unity's Q: a left drag pans, nothing is
    /// picked and no gizmo shows.
    pub hand: bool,
    /// The window has delivered raw mouse motion: the flythrough may lock
    /// the pointer and still turn.
    raw_motion: bool,
    /// The flythrough holds the pointer (locked and hidden).
    grabbed: bool,
    /// When (egui time) the wheel last changed the fly speed: the Scene
    /// view shows it for a moment.
    speed_note: Option<f64>,
}

const GRID_EXTENT: i32 = 40;

/// The platform whose variants a console-simulation profile shows (its
/// base tier: [`Viewport::target`] adds the Game view's tier).
pub fn target_of(profile: SimProfile) -> trino_scene::Target {
    match profile {
        SimProfile::Native => trino_scene::Target::Pc,
        SimProfile::N64 => trino_scene::Target::N64,
        SimProfile::N3ds => trino_scene::Target::N3ds,
        SimProfile::Web => trino_scene::Target::Web,
    }
}

/// The light the game sets for a camera at `eye`, and the stops of exposure
/// over the scene's: the scene's, but for what the cell there says (a cell's
/// `environment`, issue #377).
fn room_light(input: &ViewInput, env: &trino_scene::Environment, eye: Vec3) -> (Light, f32) {
    let scene = env.cell_env();
    let room = match input.doors.none() {
        true => input.resolved.env_at(&scene, eye, 1.0),
        false => {
            let cells = input.doors.cells(input.resolved);
            input.resolved.env_in(&cells, &scene, eye, 1.0)
        }
    };
    let light = Light {
        ambient: room.ambient,
        ambient_color: room.ambient_color,
        fog: room.fog,
        ..env.core_light()
    };
    (light, room.exposure)
}

/// `post` with `stops` more of exposure.
fn with_stops(
    post: Option<trino_core::PostSettings>,
    stops: f32,
) -> Option<trino_core::PostSettings> {
    if stops == 0.0 {
        return post;
    }
    let mut post = post.unwrap_or_default();
    post.exposure *= stops.exp2();
    Some(post)
}

impl ViewInput<'_> {
    /// Whether the `stand_in` card `item` is to be seen: its portal is
    /// selected, and its door is not previewed open.
    fn card_asked_for(&self, item: &trino_scene::DrawItem) -> bool {
        let own = |path: &[usize]| path == item.owner;
        let selected = self.selected.is_some_and(own) || self.extra.iter().any(|p| own(p));
        let open = self.doors.all || self.doors.some.contains(&item.name);
        selected && !item.from_prefab && !open
    }

    /// The cards asked for, by item: selecting a door is no edit.
    fn cards(&self) -> Vec<usize> {
        if !self.index.has(crate::index::VOLUME) {
            return Vec::new();
        }
        let items = self.resolved.items.iter().enumerate();
        items
            .filter(|(_, i)| i.stand_in() && self.card_asked_for(i))
            .map(|(n, _)| n)
            .collect()
    }
}

/// From where a view looks, for what is drawn of a scene.
struct Sight {
    /// Where its LOD levels are measured from.
    eye: Vec3,
    /// What moves the LOD starts: the quality preset's bias (#55; 1 on the
    /// consoles), and for `lod: Auto` the picture's lines and lens (ADR 0132).
    scales: (f32, f32),
    /// The interior cells in view.
    cells: u64,
    /// The item of the scene's camera it looks through: what lies past its
    /// `far` is not drawn.
    through: Option<usize>,
}

impl Sight {
    /// What is drawn of `item`: the LOD level the game picks from here (or at
    /// the Inspector's preview distance, for the entity being tuned). `None`
    /// is in a cell out of view, or past a camera's `far`.
    fn pick(&self, input: &ViewInput, item: &trino_scene::DrawItem) -> Option<LodPick> {
        // A doorway's `stand_in` card is the game's, while the room is not
        // loaded: a view that culls by cells never draws it, one that shows
        // everything only for the door that is selected.
        if !trino_core::vis::in_view(item.cell, self.cells)
            || (item.stand_in() && !(self.cells == u64::MAX && input.card_asked_for(item)))
            || input.doors.hides(input.resolved, item)
        {
            return None;
        }
        if let Some(from) = self.through.map(|i| &input.resolved.items[i])
            && let Some(view) = &from.camera
            && !item.shown_by(from, view, &input.lib.model_bounds)
        {
            return None;
        }
        Some(match input.lod_preview {
            Some((owner, d)) if item.owner == owner && !item.from_prefab => item.lod_at(d),
            _ => item.lod_in(self.eye, self.scales),
        })
    }
}

/// What a rendered frame depended on. Same key = skip the render, so it names
/// everything that changes the picture (but the modes [`Viewport`] keeps a
/// `_rendered` of): a still view is not drawn again later, and what is left out
/// stays on screen as it was.
#[derive(Debug, PartialEq)]
struct RenderKey {
    /// The scene's content; what plays, flows or scrolls has a new one on
    /// every frame.
    rev: u64,
    size: (u32, u32),
    generation: u64,
    cam: [f32; 7],
    /// The simulation's mode and contrast pick slot colors and outlines
    /// (issue #96).
    access: (u8, bool),
    animate: bool,
    grid: bool,
    /// The plain light in place of the level's.
    plain: bool,
    /// The glow of a new selection: as it ends, one picture without it.
    flashing: bool,
    lod_preview: Option<(Vec<usize>, f32)>,
    /// The key of the products drawn (issue #381).
    products: u64,
    /// The brush's version (issue #372).
    paint: u64,
    doors: crate::interior::DoorPreview,
    /// The doorway cards the selection asks for.
    cards: Vec<usize>,
}

/// A plain white light from where the camera looks, a little from above: what
/// it looks at is lit, whatever the level does (#415). No fog.
fn headlight(camera: &trino_core::Camera3) -> Light {
    let to = camera.target - camera.eye;
    let ahead = to * (1.0 / to.dot(to).sqrt().max(1e-6));
    Light {
        dir: ahead + trino_core::Vec3::new(0.0, -0.3, 0.0),
        ambient: 0.4,
        ..Light::DEFAULT
    }
}

/// The interior cells `camera` sees, in a picture of `size`.
fn cells_in_view(input: &ViewInput, camera: &trino_core::Camera3, (w, h): (u32, u32)) -> u64 {
    let screen = trino_core::Vec2::new(w as f32, h as f32);
    let has_cells = || input.resolved.items.iter().any(|i| i.vis.is_some());
    match !input.doors.none() && has_cells() {
        true => input.doors.cells(input.resolved).visible(camera, screen),
        false => input.resolved.visible_cells(camera, screen),
    }
}

/// One picture of the scene: the view's own, or the selected camera's.
struct Shot<'a> {
    rc: RenderCam,
    /// The camera in the world: what picks the lights.
    camera: trino_core::Camera3,
    light: Light,
    sight: &'a Sight,
    size: (u32, u32),
    /// What it draws of the models.
    look: Look,
    /// The entity that was just selected, and for how long.
    flash: Option<(Vec<usize>, f32)>,
    /// Without the level's lamps and halos: under the view's plain light.
    plain: bool,
}

/// What a [`Shot`] drew.
#[derive(Default)]
struct Drew {
    tris: usize,
    lod: crate::budget::LodCounts,
    lamps: usize,
}

/// Have `r` send a mesh to the graphics card when a frame first draws it, not
/// as it is loaded: a project has thousands, and a scene draws some (ADR
/// 0111). For a renderer of the editor's, before its first mesh.
pub fn meshes_when_drawn(r: &mut PcRenderer) {
    r.set_memory_policy(MemoryPolicy {
        meshes: MeshUpload::FirstDraw,
        ..MemoryPolicy::KEEP
    });
}

impl Viewport {
    /// The meshes this view has on the graphics card, in bytes, for tests.
    #[cfg(test)]
    pub fn mesh_memory(&self) -> u64 {
        self.renderer.resident_mesh_bytes()
    }

    /// The last picture drawn, for tests.
    #[cfg(test)]
    pub fn pixels(&self) -> Vec<u8> {
        self.renderer.read_offscreen()
    }

    /// The last picture of the selected camera and its width, for tests.
    #[cfg(test)]
    pub fn camera_picture(&self) -> Option<(Vec<u8>, usize)> {
        let (_, (w, h)) = self.picture?;
        let px = self.renderer.read_target(&carried::PICTURE.sized(w, h))?;
        Some((px, usize::from(w)))
    }

    /// The size of the texture egui shows it with, for tests.
    #[cfg(test)]
    pub fn camera_texture(&self) -> Option<(u16, u16)> {
        self.picture_texture.map(|t| t.1)
    }

    /// Particles of the scene's effects alive in this view, for tests.
    #[cfg(test)]
    pub fn particles_alive(&self) -> usize {
        self.effects.len()
    }

    pub fn new(render_state: RenderState, kind: ViewKind, profile: SimProfile) -> Self {
        let device = wgpu::Device::clone(&render_state.device);
        let queue = wgpu::Queue::clone(&render_state.queue);
        let mut renderer = Box::new(PcRenderer::with_device(device, queue, profile));
        meshes_when_drawn(&mut renderer);
        if kind == ViewKind::Scene {
            renderer.set_n64_look(false);
        }
        let grid = ModelId(trino_core::asset_id("__editor/grid"));
        renderer.upload_mesh(grid, grid_tmdl());
        let texture = render_state.renderer.write().register_native_texture(
            &render_state.device,
            renderer.offscreen_view(),
            wgpu::FilterMode::Nearest,
        );
        Viewport {
            kind,
            render_state,
            renderer,
            texture,
            profile,
            tier: HwTier::Base,
            quality: QualityPreset::High,
            dynres: false,
            quality_applied: None,
            cam: OrbitCam::default(),
            show_grid: true,
            choice: ViewChoice::default(),
            show_colliders: true,
            collider_marks: Overlay::default(),
            pin_marks: Overlay::default(),
            outlines: Overlay::default(),
            collision: None,
            ao_view: AoView::Game,
            ao_rendered: AoView::Game,
            shadow_view: ShadowView::Game,
            shadow_rendered: ShadowView::Game,
            surface: SurfaceView::default(),
            surface_rendered: SurfaceView::default(),
            surface_drawn: DebugView::Off,
            reading: Reading::default(),
            cvd_view: trino_core::CvdMode::Off,
            cvd_rendered: trino_core::CvdMode::Off,
            cvd_filter: trino_core::CvdMode::Off,
            cvd_filter_rendered: trino_core::CvdMode::Off,
            post_view: PostView::Game,
            post_rendered: PostView::Game,
            stereo_view: StereoView::Off,
            stereo_slider: 1.0,
            stereo_rendered: (StereoView::Off, 1.0),
            show_convergence: true,
            show_budget: true,
            web_canvas: std::env::var("TRINO_EDITOR_WEB_CANVAS")
                .ok()
                .and_then(|v| WebCanvas::parse(&v))
                .unwrap_or_default(),
            play: None,
            gizmo: GizmoMode::Translate,
            tools: Tools::default(),
            look_rendered: Look::default(),
            effects: Effects::default(),
            through: None,
            picture: None,
            picture_texture: None,
            wire: None,
            wire_lines: 0,
            uploaded_gen: u64::MAX,
            uploaded_products: 0,
            masks: Vec::new(),
            rendered: None,
            flash: None,
            #[cfg(test)]
            drawn_for: String::new(),
            last_selected: None,
            grid,
            #[cfg(test)]
            pictures: 0,
            stats: Stats {
                items: 0,
                tris: 0,
                ms: 0.0,
                frame: trino_core::FrameStats::default(),
                lod: crate::budget::LodCounts::default(),
                ao: false,
                post: false,
                shadow_tier: trino_core::ShadowTier::None,
                lamps: 0,
                renders: 0,
                times: Default::default(),
            },
            hover: None,
            taken: None,
            hovered_by: None,
            camera_was: None,
            box_start: None,
            brush: Default::default(),
            drawn: 0,
            deleting: false,
            deleted_at: None,
            fly: false,
            hand: false,
            raw_motion: false,
            grabbed: false,
            speed_note: None,
        }
    }

    fn reregister(&mut self) {
        let mut r = self.render_state.renderer.write();
        r.free_texture(&self.texture);
        self.texture = r.register_native_texture(
            &self.render_state.device,
            self.renderer.offscreen_view(),
            wgpu::FilterMode::Nearest,
        );
    }

    /// Switch the Game view's console profile (new renderer, re-upload)
    /// and hardware tier: `N64` + `Expanded` is the N64 with the Expansion
    /// Pak, `N3ds` + `Expanded` the New 3DS (the PC and the Web have one
    /// tier). A new tier on the same console keeps the renderer and
    /// changes its caps.
    pub fn set_profile_tier(&mut self, profile: SimProfile, tier: HwTier, project: &Project) {
        let tier = if profile.has_tiers() {
            tier
        } else {
            HwTier::Base
        };
        if profile != self.profile {
            let device = wgpu::Device::clone(&self.render_state.device);
            let queue = wgpu::Queue::clone(&self.render_state.queue);
            *self.renderer = PcRenderer::with_device(device, queue, profile);
            meshes_when_drawn(&mut self.renderer);
            self.renderer.upload_mesh(self.grid, grid_tmdl());
            project.upload_all(&mut self.renderer);
            project.upload_platform_sprites(&mut self.renderer, target_of(profile));
            self.uploaded_gen = project.generation;
            self.uploaded_products = 0;
            self.brush.forget();
            self.profile = profile;
            self.quality_applied = None;
            self.reregister();
        } else if tier == self.tier {
            return;
        }
        self.set_tier(tier);
    }

    /// Game view, PC and Web profiles: draw with `settings` (the previewed
    /// preset's, from the Quality tab), dynamic resolution as the toolbar
    /// says and no frame cap (the editor paints when it needs to). The
    /// console profiles keep their fixed look.
    pub fn preview_quality(&mut self, settings: QualitySettings) {
        if self.kind != ViewKind::Game || !self.profile.is_native() {
            return;
        }
        let q = QualitySettings {
            dynamic_resolution: match (self.dynres, settings.dynamic_resolution) {
                (false, _) => None,
                (true, Some(d)) => Some(d),
                (true, None) => Some(trino_core::DynRes::DEFAULT),
            },
            frame_limit: trino_core::FrameLimit::VSync,
            ..settings
        };
        if self.quality_applied != Some(q) {
            self.renderer.apply_quality(&q);
            self.quality_applied = Some(q);
            self.rendered = None;
        }
    }

    /// The 3D's render scale now (1 on the consoles; dynamic resolution
    /// moves it).
    pub fn render_scale(&self) -> f32 {
        self.renderer.render_scale()
    }

    /// The settings the Game view draws with (`None`: a console's fixed
    /// look).
    pub fn quality_settings(&self) -> Option<QualitySettings> {
        self.quality_applied.filter(|_| self.profile.is_native())
    }

    /// Put the Game view on `tier` hardware of its console (nothing to
    /// re-upload: the renderer keeps its profile and changes its caps).
    pub fn set_tier(&mut self, tier: HwTier) {
        self.tier = if self.profile.has_tiers() {
            tier
        } else {
            HwTier::Base
        };
        self.renderer.set_hw_tier(self.tier);
        self.rendered = None;
    }

    /// The platform whose variants this view shows: its profile's, on its
    /// hardware tier (`n64_expanded`, `n3ds_new`).
    pub fn target(&self) -> trino_scene::Target {
        target_of(self.profile).with_tier(self.tier)
    }

    /// The Game view's name for what it simulates: `N64`, `N64+Pak`,
    /// `3DS`, `New 3DS`, `PC`, `Web`.
    pub fn target_label(&self) -> &'static str {
        self.target().label()
    }

    /// The stereo the Game view draws a scene with (issue #63): the scene's
    /// own `environment.stereo`, else — while a preview is on, so an author
    /// can tune before writing the block — the default one
    /// (`StereoDef::default()`). `None`: mono.
    pub fn stereo_for(&self, scene: &Scene) -> Option<trino_core::StereoSettings> {
        scene.environment.core_stereo().or_else(|| {
            (self.stereo_view != StereoView::Off).then(|| trino_scene::StereoDef::default().core())
        })
    }

    /// The stereo preview the renderer last drew with (tests).
    #[cfg(test)]
    pub fn renderer_stereo_view(&self) -> StereoView {
        self.renderer.stereo_view()
    }

    /// The correction filter this view's renderer draws (tests).
    #[cfg(test)]
    pub fn renderer_cvd_filter(&self) -> trino_core::CvdMode {
        self.renderer.cvd_filter()
    }

    /// Re-upload changed assets (live reload).
    pub fn upload(&mut self, project: &Project, changed: &[String]) {
        project.upload_some(&mut self.renderer, changed);
        project.upload_platform_sprites(&mut self.renderer, target_of(self.profile));
        self.rendered = None;
    }

    /// The scene's environment as this view's console bakes it: graded
    /// through its `post.grading` when the manifest bakes the scene with
    /// `bake_grading` and this is a console's Game view (`None` otherwise).
    fn console_grading(&self, input: &ViewInput) -> Option<trino_scene::Environment> {
        if self.kind != ViewKind::Game
            || !matches!(self.profile, SimProfile::N64 | SimProfile::N3ds)
        {
            return None;
        }
        let rel = input
            .scene_path
            .strip_prefix(&input.project.root)
            .unwrap_or(input.scene_path);
        let baked = input
            .project
            .bake_grading
            .iter()
            .any(|f| std::path::Path::new(f) == rel);
        let grading = input.scene.environment.post.as_ref()?.grading.as_deref()?;
        let lut = input.project.lut(grading).filter(|_| baked)?;
        Some(input.scene.environment.graded(&lut))
    }

    /// Was it drawn in the last frame, or in this one? (Not while another tab
    /// is over it.)
    pub fn shown(&self, ctx: &egui::Context) -> bool {
        ctx.cumulative_frame_nr() <= self.drawn + 1
    }

    /// The marks laid out in the last frame, of items that may have one.
    #[cfg(test)]
    pub fn marks_made(&self) -> usize {
        self.collider_marks.made + self.pin_marks.made + self.outlines.made
    }

    /// The budget's line of the colliders, as it was last made.
    #[cfg(test)]
    pub fn kept_collision_line(&self) -> Option<&str> {
        let (_, line) = self.collision.as_ref()?;
        line.as_ref().map(|l| l.0.as_str())
    }

    /// The entity under the pointer.
    #[cfg(test)]
    pub fn hovered(&self) -> Option<&[usize]> {
        self.hover.as_deref()
    }

    /// Keep the marks of a scene of more than `over` items as a picture.
    #[cfg(test)]
    pub fn keep_marks(&mut self, over: usize) {
        self.collider_marks.live = over;
        self.pin_marks.live = over;
        self.outlines.live = over;
    }

    /// Internal resolution of this view's renderer.
    pub fn internal_size(&self) -> (u32, u32) {
        self.renderer.internal_size()
    }

    /// `TRINO_SIM` for a game started from the editor: the profile on its
    /// tier (`n64x`, `3dsnew`).
    pub fn profile_key(&self) -> &'static str {
        self.profile.key(self.tier)
    }

    /// Fly mode is on (RMB held on the Scene view): WASD/QE/Shift move the
    /// camera, so the app's own key shortcuts stand down.
    /// Lock and hide the pointer for the flythrough, or let it go.
    fn grab(&mut self, ctx: &egui::Context, on: bool) {
        if self.grabbed == on {
            return;
        }
        self.grabbed = on;
        use egui::{ViewportCommand, viewport::CursorGrab};
        ctx.send_viewport_cmd(ViewportCommand::CursorGrab(if on {
            CursorGrab::Locked
        } else {
            CursorGrab::None
        }));
        ctx.send_viewport_cmd(ViewportCommand::CursorVisible(!on));
    }

    /// The flythrough holds the pointer (tests).
    #[cfg(test)]
    pub fn grabbing(&self) -> bool {
        self.grabbed
    }

    pub fn flying(&self) -> bool {
        self.fly
    }

    pub fn focus_on(&mut self, input: &ViewInput, path: &[usize]) {
        if let Some((c, r)) = selection_sphere(input, path) {
            self.cam.focus(c, r);
        }
    }

    /// From where this view draws the scene. The Game view leaves out the
    /// cells out of view like the game does; the Scene view shows everything
    /// (it is for editing), and near-orthographic, when it draws from far
    /// away, LOD still measures from the orbit eye.
    fn sight(&self, input: &ViewInput) -> Sight {
        let through = self.through.as_ref();
        let camera = self.camera(input);
        let size = self.renderer.internal_size();
        let (eye, cells) = match (self.kind, through) {
            (ViewKind::Scene, None) => (self.cam.eye(), u64::MAX),
            _ => (camera.eye, cells_in_view(input, &camera, size)),
        };
        Sight {
            eye,
            scales: self.lod_scales(size.1, camera.fov_y),
            cells,
            through: through.map(|t| t.item),
        }
    }

    /// What moves the LOD starts in a picture of `lines` lines.
    fn lod_scales(&self, lines: u32, fov_y: f32) -> (f32, f32) {
        let bias = trino_core::Renderer::lod_bias(&*self.renderer);
        (bias, trino_core::scene::lod_view(lines as f32, fov_y))
    }

    /// The camera this view shows the scene from.
    fn camera(&self, input: &ViewInput) -> trino_core::Camera3 {
        match (self.kind, &self.through) {
            (ViewKind::Scene, Some(t)) => t.camera,
            (ViewKind::Scene, None) => self.cam.camera(),
            (ViewKind::Game, _) => input.scene.environment.core_camera(),
        }
    }

    /// Whether what was just selected still glows.
    pub fn flashing(&self) -> bool {
        let glow = |(_, since): &(_, Instant)| since.elapsed().as_secs_f32() < 0.6;
        self.flash.as_ref().is_some_and(glow)
    }

    /// The paths the view keeps, for what moves them: instances opened and
    /// closed.
    pub(crate) fn each_path(&mut self, f: &mut dyn FnMut(&mut Vec<usize>)) {
        self.taken.iter_mut().for_each(|t| t.each_path(f));
    }

    /// Look through this camera of the scene; `None`: no longer, the view is
    /// what it was before.
    pub fn look_through(&mut self, to: Option<Through>) {
        self.rendered = None;
        // (Moved behind another tab, the view is its own already.)
        let last = self.through.take().filter(|t| !t.left(&self.cam));
        self.through = match (to, last) {
            (Some(to), Some(last)) => Some(to.instead_of(&last)),
            (Some(to), None) => Some(to),
            (None, last) => {
                self.cam = last.map_or(self.cam, |t| t.own());
                None
            }
        };
    }

    /// The camera this view looks through.
    pub fn through(&self) -> Option<&Through> {
        self.through.as_ref()
    }

    /// The camera looked through is of the entity at `path` now, or gone
    /// (`None`), or in a file put `away`: then the view stays where it is, and
    /// this says why.
    pub fn keep_looking(
        &mut self,
        path: Option<&[usize]>,
        scene: &trino_scene::Scene,
        resolved: &Resolved,
        away: bool,
    ) -> Result<(), String> {
        let Some(t) = &mut self.through else {
            return Ok(());
        };
        let kept = match away {
            true => Err("its file is put away".into()),
            false => t.keep(path, scene, resolved),
        };
        let kept = kept.map_err(|why| format!("no longer looking through {}: {why}", t.name()));
        if kept.is_err() {
            self.through = None;
            self.rendered = None;
        }
        kept
    }

    /// Be where the camera looked through is now, unless somebody moved the
    /// view: from there on it is the view's own again.
    fn follow_camera(&mut self, input: &ViewInput) {
        let Some(t) = &mut self.through else {
            return;
        };
        if t.left(&self.cam) {
            self.through = None;
            self.rendered = None;
        } else {
            t.follow(input.resolved, &mut self.cam);
        }
    }

    /// The selected camera to show a small picture of: its item, and where.
    fn picture_of(&self, input: &ViewInput, view: Rect) -> Option<(usize, Rect)> {
        let path = input.selected?;
        if self.kind == ViewKind::Game || !input.index.has(index::CAMERA) {
            return None;
        }
        let item = carried::camera_of(input.resolved, path)?;
        let through = self.through.as_ref().map(|t| t.item);
        (through != Some(item)).then_some((item, carried::picture_place(view)?))
    }

    /// The Scene view lights the scene with its own plain light: none of the
    /// level's (a picture through a camera of the scene is the game's).
    fn plain_light(&self) -> bool {
        self.kind == ViewKind::Scene && self.through.is_none() && !self.choice.level_lights
    }

    /// What this view draws of the models: the Game view all of them.
    fn look(&self) -> Look {
        match self.kind {
            ViewKind::Scene => self.tools.look,
            ViewKind::Game => Look::Shaded,
        }
    }

    /// How this view draws the world.
    fn space(&self) -> Space {
        match (self.kind, &self.through) {
            (ViewKind::Scene, None) => {
                let RenderCam { scale, pull, .. } = self.cam.render_cam();
                Space { scale, pull }
            }
            _ => Space::WORLD,
        }
    }

    /// Have the next frame drawn as its surface view asks (the wireframe and
    /// the colliders-only looks draw no surface).
    fn ask_surface(&mut self) {
        let shown = match self.look() {
            Look::Shaded => self.surface,
            _ => SurfaceView::default(),
        };
        let space = self.space();
        self.surface_drawn = shown.ask(&mut self.renderer, space);
    }

    /// The platform whose `[art]` target the `density` view reads.
    pub fn density_platform(&self) -> trino_asset_pipeline::Platform {
        trino_asset_pipeline::Platform::of(target_of(self.profile))
    }

    /// The surface views this look has, and the depth's range.
    pub fn surface_menu(&mut self, ui: &mut egui::Ui) {
        let r = &self.renderer;
        if surface_menu(ui, &mut self.surface, |v| r.offers_view(v)) {
            self.tools.look = Look::Shaded;
        }
    }

    fn surface_button(&mut self, ui: &mut egui::Ui) {
        let r = &self.renderer;
        if surface_button(ui, &mut self.surface, |v| r.offers_view(v)) {
            self.tools.look = Look::Shaded;
        }
    }

    // ------------------------------------------------------------ render --

    fn render(&mut self, input: &ViewInput, size: (u32, u32)) {
        let started = Instant::now();
        if self.kind == ViewKind::Scene {
            self.renderer.set_internal_size(size.0, size.1);
        }
        // A console's Game view shows the scene's colors as that console's
        // bake grades them (`bake_grading`, issue #64).
        let graded = self.console_grading(input);
        let env = graded.as_ref().unwrap_or(&input.scene.environment);
        let clear = env.clear;
        let stereo = match self.kind {
            ViewKind::Game => self.stereo_for(input.scene),
            ViewKind::Scene => None,
        };
        self.ask_surface();
        let r = &mut *self.renderer;
        r.begin_frame(Color::rgb(clear[0], clear[1], clear[2]));
        // Water surfaces flow with the preview clock; ripples dropped from
        // the material inspector ring out.
        r.set_water(input.water.0, input.water.1);
        r.set_wind(input.water.0, env.core_wind().as_ref());
        r.set_linear_light(env.core_linear_light().as_ref());
        r.set_linear_blend(env.core_linear_blend().as_ref());
        // What the selected camera sees, before any draw of this view.
        if let Some((item, (w, h))) = self.picture {
            self.draw_picture(input, env, item, (w, h));
        }
        let plain = self.plain_light();
        let r = &mut *self.renderer;
        if plain {
            r.set_linear_light(None);
        }
        // Stereo before any draw (the 3DS profile records the top screen
        // and replays it per eye; every other profile ignores it).
        r.set_stereo(stereo.as_ref());
        // The Scene view may draw near-orthographic: a far camera over a
        // scaled-down world (`RenderCam`).
        let rc = match (self.kind, &self.through) {
            (ViewKind::Scene, None) => self.cam.render_cam(),
            (ViewKind::Scene, Some(t)) => RenderCam::plain(t.camera),
            (ViewKind::Game, _) => RenderCam::plain(env.core_camera()),
        };
        let camera = rc.camera;
        let ortho = rc.scale != 1.0;
        let place = |m: &trino_core::Mat34| if ortho { rc.world.mul(m) } else { *m };
        r.set_camera(&camera);
        // (Through a camera of the scene, the picture is the game's.)
        let own = self.kind == ViewKind::Scene && self.through.is_none();
        let (light, stops) = match own {
            true => (env.core_light(), 0.0),
            false => room_light(input, env, camera.eye),
        };
        let fog = match own {
            true => scene_view_fog(light.fog, self.cam.dist),
            false => light.fog,
        };
        let light = match plain {
            true => headlight(&camera),
            false => Light {
                fog: rc.fog(fog),
                ..light
            },
        };

        // (A surface view has the scene's own surfaces and draw calls.)
        if own && self.show_grid && !self.surface_drawn.is_active() {
            // The grid fades into the background with distance.
            let d = self.cam.dist;
            r.set_light(&Light {
                fog: rc.fog(Fog {
                    color: Color::rgb(clear[0], clear[1], clear[2]),
                    near: d * 0.6,
                    far: d * 2.4 + 12.0,
                }),
                ..light
            });
            r.draw_model_matrix(
                self.grid,
                &place(&trino_core::Mat34::IDENTITY),
                Material::VertexLit,
                &ModelParams {
                    shading: Shading::Unlit,
                    double_sided: true,
                    ..ModelParams::DEFAULT
                },
            );
        }
        r.set_light(&light);
        // The scene's screen-space AO (the native profile runs it; the
        // console profiles show the AO baked into the models).
        r.set_ao_view(match self.kind {
            ViewKind::Scene => self.ao_view,
            ViewKind::Game => AoView::Game,
        });
        r.set_ambient_occlusion(env.core_ao().map(|a| rc.ao(a)).as_ref());
        // The scene's shadows (ADR 0025) at the previewed profile's tier,
        // onto its receivers; the Scene view's menu turns them off or
        // paints them in the debug color.
        r.set_shadow_view(match self.kind {
            ViewKind::Scene => self.shadow_view,
            ViewKind::Game => ShadowView::Game,
        });
        r.set_shadows(env.core_shadows().filter(|_| !plain).as_ref());
        r.set_cvd_view(self.cvd_view);
        r.set_cvd_filter(self.cvd_filter);
        // The post stack (issue #64): the native profile and the Web run it,
        // the console profiles draw their bake's grading.
        r.set_post_view(match self.kind {
            ViewKind::Scene => self.post_view,
            ViewKind::Game => PostView::Game,
        });
        let post = with_stops(env.core_post(), stops);
        r.set_post(post.filter(|_| !plain).as_ref());
        r.set_shadow_receivers(&input.resolved.receivers());

        let flash = self
            .flash
            .as_ref()
            .map(|(p, t)| (p.clone(), t.elapsed().as_secs_f32()));
        let sight = self.sight(input);
        // The wireframe and the colliders-only views draw no model's faces.
        let look = self.look();
        let (w, h) = self.renderer.internal_size();
        let seen_from = match own {
            true => trino_core::Camera3 {
                eye: sight.eye,
                target: self.cam.target,
                fov_y: self.cam.fov,
                ..trino_core::Camera3::DEFAULT
            },
            false => camera,
        };
        let shot = Shot {
            rc,
            camera: seen_from,
            light,
            sight: &sight,
            size: (w, h),
            look,
            flash,
            plain,
        };
        let drew = self.draw_shot(input, &shot);
        let r = &mut *self.renderer;
        if self.kind == ViewKind::Game {
            for item in &input.resolved.items {
                if let Some(s) = &item.sprite {
                    let t = s.tint;
                    r.draw_sprite(
                        SpriteId(s.id.0),
                        TVec2::new(s.pos[0], s.pos[1]),
                        &SpriteParams {
                            scale: TVec2::new(s.scale[0], s.scale[1]),
                            rotation: s.rotation,
                            tint: Color::rgba(t[0], t[1], t[2], t[3]),
                            flip_x: s.flip_x,
                            flip_y: s.flip_y,
                            ..SpriteParams::DEFAULT
                        },
                    );
                }
            }
            // The audio inspector's caption preview (issue #96), last: on
            // the 3DS profile `SecondScreen` moves the frame to the bottom.
            if let Some((preview, langs, lang)) = input.captions
                && !preview.queue.is_empty()
            {
                // The editor's preview language, else the default one.
                let lang = lang
                    .map(str::to_string)
                    .or_else(|| langs.default.clone())
                    .or_else(|| langs.names().into_iter().next())
                    .unwrap_or_default();
                let strings = langs.strings(&lang);
                let style = trino_core::access::CaptionStyle {
                    place: preview.place,
                    ..trino_core::access::CaptionStyle::DEFAULT
                };
                preview.queue.draw(r, &strings, &style);
            }
        }
        r.end_frame();
        self.wire_lines = 0;
        if look == Look::Wireframe {
            let (device, queue) = (&self.render_state.device, &self.render_state.queue);
            let wire = self.wire.get_or_insert_with(|| Wire::new(device));
            let items = input.resolved.items.iter();
            // (Through a camera, only what it sees: the own view sees all.)
            let items = items.filter(|i| own || sight.pick(input, i).is_some());
            let models = items.filter_map(|i| Some((i.model.as_ref()?.0, place(&i.matrix))));
            let picture = (r.offscreen_view(), (w, h));
            self.wire_lines = wire.draw(device, queue, input.project, picture, &camera, models);
        }
        self.stats = Stats {
            items: input.resolved.items.len(),
            tris: drew.tris,
            ms: started.elapsed().as_secs_f32() * 1000.0,
            frame: r.stats(),
            lod: drew.lod,
            ao: r.frame_times().ao_passes > 0,
            post: r.frame_times().post_passes > 0,
            shadow_tier: r.shadow_tier(),
            lamps: drew.lamps,
            renders: self.stats.renders.wrapping_add(1),
            times: r.frame_times(),
        };
    }

    /// The bytes of the painted masks on the renderer, for tests.
    #[cfg(test)]
    pub fn mask_bytes(&self) -> u64 {
        self.renderer.mask_bytes()
    }

    /// Play `session` here, with the meshes its scene's products made.
    pub fn play_here(&mut self, session: PlaySession) {
        for m in &session.models {
            self.renderer.upload_mesh(m.id, m.tmdl.clone());
        }
        for (id, blob) in &session.masks {
            self.renderer.upload_mask(*id, blob);
            self.masks.push(*id);
        }
        // (The view's own are uploaded again when it draws the scene.)
        self.uploaded_products = 0;
        self.play = Some(session);
    }

    /// Draw the scene's 3D as `shot` sees it, on the target or the screen.
    fn draw_shot(&mut self, input: &ViewInput, shot: &Shot) -> Drew {
        let Shot {
            rc, sight, look, ..
        } = shot;
        if let Some(o) = input.products
            && self.uploaded_products != o.key
        {
            for m in &o.models {
                self.renderer.upload_mesh(m.id, m.tmdl.clone());
            }
            for (id, blob) in &o.mask_blobs {
                self.renderer.upload_mask(*id, blob);
                self.masks.push(*id);
            }
            self.uploaded_products = o.key;
        }
        // The brush's masks go over the products' until those have the paint.
        self.brush.products(input.products.map(|o| o.key));
        for (id, blob) in self.brush.uploads() {
            self.renderer.upload_mask(id, &blob);
            self.masks.push(id);
        }
        // Those nothing names any more go (a stroke's, an older scene's).
        if let Some(o) = input.products {
            self.masks.sort_unstable();
            self.masks.dedup();
            let (renderer, brush) = (&mut self.renderer, &self.brush);
            self.masks.retain(|&id| {
                let named = brush.shows(id) || o.mask_blobs.iter().any(|(m, _)| *m == id);
                if !named {
                    renderer.remove_mask(id);
                }
                named
            });
        }
        let camera = rc.camera;
        let ortho = rc.scale != 1.0;
        let place = |m: &trino_core::Mat34| if ortho { rc.world.mul(m) } else { *m };
        let r = &mut *self.renderer;
        r.set_camera(&camera);
        r.set_light(&shot.light);
        // The scene's lights (issue #176): the ones the previewed target
        // picks from this camera, the same picture whatever was drawn before.
        let (w, h) = shot.size;
        let view =
            trino_core::LightView::new(&shot.camera, trino_core::Vec2::new(w as f32, h as f32));
        let mut lamps = trino_core::LightPicker::new();
        if !shot.plain {
            let sources = input.resolved.light_sources(sight.cells);
            lamps.pick(&view, r.caps(), f32::INFINITY, sources);
        }
        let (lights, shadows) = rc.lamps(&lamps);
        r.set_local_lights(&lights);
        r.set_light_shadows(&shadows);
        let mut drew = Drew {
            lamps: lights.len(),
            ..Drew::default()
        };
        let lod = &mut drew.lod;
        let overlay = input.products;
        let shown = input.resolved.items.iter().enumerate();
        // Each item with the painted mask it draws (issue #372).
        let brush = &self.brush;
        // (While the brush paints an item that a copy stands for, a burn's,
        // the item itself draws with the brush's mask, and its copy waits.)
        let painting =
            |i: usize| brush.mask(i).is_some() && overlay.is_some_and(|o| o.copies.contains(&i));
        // (While it paints a piece a cluster draws for, the clusters are away
        // and their pieces draw as they are: the two would lie on each other.)
        let apart = overlay.is_some_and(|o| o.merged.iter().any(|&i| brush.mask(i).is_some()));
        let shown = shown
            .filter(|(i, _)| {
                painting(*i)
                    || overlay
                        .is_none_or(|o| !o.hidden.contains(i) || apart && o.merged.contains(i))
            })
            .map(|(i, item)| {
                let mask = brush.mask(i);
                let mask = mask.or_else(|| overlay.and_then(|o| o.masks.get(&i).copied()));
                (mask, item)
            })
            .chain(overlay.into_iter().flat_map(|o| {
                let masks = o.extra_masks.iter().copied().chain(std::iter::repeat(None));
                let extra = masks.zip(&o.extra).enumerate();
                extra
                    .filter(move |(n, (_, item))| {
                        !o.copies.get(*n).is_some_and(|&i| painting(i))
                            && !(apart && o.is_cluster(item))
                    })
                    .map(|(_, drawn)| drawn)
            }));
        for (mask, item) in shown.filter(|_| *look == Look::Shaded) {
            let Some(pick) = sight.pick(input, item) else {
                continue;
            };
            if !item.lod.is_empty() {
                match pick {
                    LodPick::Model(id) if item.model.as_ref().map(|m| m.0) == Some(id) => {
                        lod.full += 1
                    }
                    LodPick::Model(_) => lod.light += 1,
                    LodPick::Impostor(_) => lod.impostor += 1,
                    LodPick::None => lod.culled += 1,
                }
            }
            let lod_id = match pick {
                LodPick::Model(id) => id,
                LodPick::Impostor(imp) => {
                    imp.draw(r, &place(&item.matrix), camera.eye, item.params.tint);
                    drew.tris += 2;
                    continue;
                }
                LodPick::None => continue,
            };
            let id = &lod_id;
            let mut params = view_params(item, &input.access);
            let mut flashing = None;
            if !input.animate {
                params.anim = None;
            }
            if let Some((path, age)) = &shot.flash
                && item.owner.starts_with(path)
                && *age < 0.6
            {
                // Selection flash: a soft accent glow that eases out.
                let k = (1.0 - age / 0.6).powi(2);
                // (Over the emissive as it shows: its strength is folded in.)
                let flash = |emissive: &mut Color, strength: &mut trino_core::EmissiveStrength| {
                    let lit = strength.get();
                    *strength = trino_core::EmissiveStrength::ONE;
                    let add = |v: u8, a: f32| (v as f32 * lit + a * k).min(255.0) as u8;
                    *emissive = Color::rgb(
                        add(emissive.r, 70.0),
                        add(emissive.g, 50.0),
                        add(emissive.b, 120.0),
                    );
                };
                flash(&mut params.emissive, &mut params.emissive_strength);
                if !item.surfaces.is_empty() {
                    let own = flashing.insert(item.clone());
                    for s in &mut own.surfaces {
                        flash(&mut s.emissive, &mut s.emissive_strength);
                    }
                }
            }
            if let Some(m) = input.project.model_by_id(*id) {
                drew.tris += m.tris;
            }
            // As the game draws it: a material for each submesh, a liquid,
            // and in high contrast the outline's ring first (issue #96).
            let access = trino_core::scene::NodeAccess {
                high_contrast: input.access.1.high_contrast,
                camera: Some(&camera),
                ..trino_core::scene::NodeAccess::NONE
            };
            let item = flashing.as_ref().unwrap_or(item);
            r.set_draw_mask(mask);
            item.draw_with(r, *id, &place(&item.matrix), &params, &access);
            r.set_draw_mask(None);
        }
        // The scene's plants (issue #374): thinned with distance in the Game
        // view, as a game draws them; whole in the Scene view.
        if *look == Look::Shaded
            && let Some(o) = input.products
            && input.resolved.plants_seen(sight.cells)
        {
            let eye = shot.camera.eye;
            let view = match self.kind {
                ViewKind::Game => {
                    let q = self.quality_applied.filter(|_| self.profile.is_native());
                    FoliageView::with_quality(eye, &q.unwrap_or(QualitySettings::HIGH))
                }
                ViewKind::Scene => FoliageView {
                    near: f32::MAX / 4.0,
                    far: f32::MAX / 2.0,
                    ..FoliageView::new(eye)
                },
            };
            for (_, blob) in &o.foliage {
                if let Ok(foliage) = Foliage::parse(blob) {
                    foliage.draw_under(r, &view, ortho.then_some(&rc.world));
                }
            }
        }
        // Glows (issue #64): halos where the previewed target has no bloom.
        for item in &input.resolved.items {
            if *look == Look::Shaded
                && !shot.plain
                && let Some(g) = &item.glow
                && sight.pick(input, item).is_some()
            {
                let p = place(&item.matrix).transform_point(trino_core::Vec3::ZERO);
                let g = trino_core::Glow {
                    radius: g.radius * rc.scale,
                    ..*g
                };
                trino_core::draw_glow(r, &g, p);
            }
        }
        // The entities' effects (issue #339), after what they stand in.
        if *look == Look::Shaded {
            self.effects.draw(r, rc);
        }
        drew
    }

    /// Draw what the camera of `item` sees into [`carried::PICTURE`]: the
    /// scene with its light and fog, without the shadows, the occlusion and
    /// the post-processing, which no render target has.
    fn draw_picture(
        &mut self,
        input: &ViewInput,
        env: &trino_scene::Environment,
        item: usize,
        (w, h): (u16, u16),
    ) {
        let from = &input.resolved.items[item];
        let Some(view) = from.camera else { return };
        let camera = view.at(&from.matrix);
        let size = (u32::from(w), u32::from(h));
        let clear = Color::rgb(env.clear[0], env.clear[1], env.clear[2]);
        if !self
            .renderer
            .begin_target(&carried::PICTURE.sized(w, h), clear)
        {
            return;
        }
        let sight = Sight {
            eye: camera.eye,
            scales: self.lod_scales(size.1, camera.fov_y),
            cells: cells_in_view(input, &camera, size),
            through: Some(item),
        };
        self.draw_shot(
            input,
            &Shot {
                rc: RenderCam::plain(camera),
                camera,
                light: room_light(input, env, camera.eye).0,
                sight: &sight,
                size,
                // (The game's picture, whatever this view shows.)
                look: Look::Shaded,
                flash: None,
                plain: false,
            },
        );
        self.renderer.end_target();
    }

    /// The picture's texture for egui, once its size is another.
    fn register_picture(&mut self) {
        let Some((_, size)) = self.picture else {
            return;
        };
        if self.picture_texture.is_some_and(|t| t.1 == size) {
            return;
        }
        let target = carried::PICTURE.sized(size.0, size.1);
        let Some(view) = self.renderer.target_view(&target) else {
            return;
        };
        let mut r = self.render_state.renderer.write();
        if let Some((old, _)) = self.picture_texture.take() {
            r.free_texture(&old);
        }
        let device = &self.render_state.device;
        let id = r.register_native_texture(device, view, wgpu::FilterMode::Linear);
        self.picture_texture = Some((id, size));
    }

    /// The model whose surface shows under `pos`, and which of its submeshes
    /// (none with `whole`): what a material dropped there goes on. It is
    /// looked for in what this view draws, triangle by triangle: a wall
    /// behind a fence is hit through the gaps, and what is not in the picture
    /// (a LOD level that culls, a cell out of view, a face from behind) is
    /// not there. `Err` is why it takes no material from here.
    ///
    /// It is asked every frame while something is dragged: the vertices of a
    /// model are gone through only where the ray enters its bound, nearest
    /// first, up to the first surface nearer than the bounds left.
    pub(crate) fn surface_at(
        &self,
        proj: &Proj,
        input: &ViewInput,
        pos: Pos2,
        whole: bool,
    ) -> Option<Result<crate::dress::Target, String>> {
        let hit = match self.hit_at(proj, input, pos)? {
            Ok(hit) => hit,
            Err(why) => return Some(Err(why)),
        };
        let item = hit.item;
        if hit.impostor {
            return Some(Err(format!(
                "`{}` is a picture of itself from this far (an impostor): go nearer",
                item.name
            )));
        }
        // What is there has the entity's `material`: the whole model's.
        if !hit.own && !whole && !item.surfaces.is_empty() {
            return Some(Err(format!(
                "`{}` is a lighter model from this far, and has a material for each submesh: \
                 go nearer, or hold Alt for the whole model",
                item.name
            )));
        }
        let part = crate::dress::owner_of(input.scene, input.lib, &item.owner, &item.name);
        Some(part.and_then(|part| {
            let target = crate::dress::Target {
                path: item.owner.clone(),
                part,
                slot: (hit.own && !whole).then_some((hit.sub, hit.submeshes)),
                platform: self.target(),
            };
            crate::dress::check(input.scene, input.lib, &target).map(|()| target)
        }))
    }

    /// The projector a decal material dropped at `pos` makes: on the surface
    /// there, facing out of it.
    pub(crate) fn decal_at(
        &self,
        proj: &Proj,
        input: &ViewInput,
        pos: Pos2,
        material: &str,
    ) -> Option<Result<DecalDrop, String>> {
        let hit = match self.hit_at(proj, input, pos)? {
            Ok(hit) => hit,
            Err(why) => return Some(Err(why)),
        };
        let item = hit.item;
        // A decal is cut from `static` surfaces alone: the one it is dropped
        // on becomes one, or it would show nothing.
        let make_static = match item.art.as_ref().is_some_and(|a| a.fixed) {
            true => None,
            false => {
                if input.resolved.of_a_leaf(item) {
                    return Some(Err(format!(
                        "no decal shows on `{}`, a door's leaf: it moves with the door",
                        item.name
                    )));
                }
                if let Some(why) = crate::dress::not_static(input.scene, input.lib, &item.owner) {
                    return Some(Err(format!(
                        "no decal shows on `{}`, which cannot be `static` ({why})",
                        item.name
                    )));
                }
                Some(item.owner.clone())
            }
        };
        let (o, d) = proj.ray(pos);
        let at = o + d * hit.distance;
        let mut entity = crate::dress::projector(material, at, hit.normal);
        if let Some(decal) = &mut entity.decal {
            crate::dress::take_strip(decal, input.lib, &input.project.trims);
        }
        Some(Ok(DecalDrop {
            entity,
            on: item.name.clone(),
            make_static,
        }))
    }

    /// The surface this view shows under `pos`.
    fn hit_at<'i>(
        &self,
        proj: &Proj,
        input: &ViewInput<'i>,
        pos: Pos2,
    ) -> Option<Result<SurfaceHit<'i>, String>> {
        use trino_scene::DrawItem;
        if !proj.rect.contains(pos) {
            return None;
        }
        if self.look() != Look::Shaded {
            let why = "no material shows in this view mode: choose Shaded first";
            return Some(Err(why.into()));
        }
        let (o, d) = proj.ray(pos);
        let sight = self.sight(input);
        let any_scale = trino_core::Renderer::caps(&*self.renderer).any_scale;
        let pose = |item: &DrawItem| item.params.anim.filter(|_| input.animate);
        // A crowd often walks in step: the spheres of each model's last poses.
        let mut spheres = std::collections::HashMap::<u32, Vec<_>>::new();
        let mut sphere = |asset: &crate::project::ModelAsset, anim| {
            let known = spheres.entry(asset.id).or_default();
            let mut last = known.iter().rev().take(4);
            if let Some((_, sphere)) = last.find(|(a, _)| *a == anim) {
                return *sphere;
            }
            let sphere = asset.posed_sphere(anim);
            known.push((anim, sphere));
            sphere
        };
        let bound = |item| {
            let item: &DrawItem = item;
            let own = item.model.as_ref()?.0;
            let (drawn, impostor) = match sight.pick(input, item)? {
                LodPick::Model(id) => (id, false),
                LodPick::Impostor(_) => (own, true),
                LodPick::None => return None,
            };
            let asset = input.project.model_by_id(drawn)?;
            let world = &item.matrix;
            let posed = || sphere(asset, pose(item));
            let t = picking::enters((o, d), world, asset, posed)?;
            Some((t, item, asset, impostor))
        };
        let mut bounds: Vec<_> = input.resolved.items.iter().filter_map(bound).collect();
        bounds.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best: Option<SurfaceHit<'i>> = None;
        for (t, item, asset, impostor) in bounds {
            if best.as_ref().is_some_and(|b| b.distance < t) {
                break; // every bound from here on begins behind that surface
            }
            let Ok(mesh) = trino_core::render3d::Mesh::from_tmdl(&asset.tmdl) else {
                continue;
            };
            let own = item.model.as_ref().is_some_and(|(id, _)| id.0 == asset.id);
            let drawn = crate::dress::Drawn {
                matrix: &item.matrix,
                anim: pose(item),
                // (As `DrawItem::draw_with`: a LOD level has one material.)
                surfaces: if own { &item.surfaces } else { &[] },
                double_sided: item.params.double_sided,
                any_scale,
            };
            if let Some((t, sub, normal)) = crate::dress::ray_mesh_at(o, d, &mesh, &drawn)
                && best.as_ref().is_none_or(|b| t < b.distance)
            {
                best = Some(SurfaceHit {
                    distance: t,
                    sub,
                    submeshes: mesh.submesh_count(),
                    item,
                    own,
                    impostor,
                    normal,
                });
            }
        }
        best.map(Ok)
    }

    // -------------------------------------------------------------- show --

    pub fn show(&mut self, ui: &mut egui::Ui, input: &ViewInput) -> Vec<ViewAction> {
        let mut actions = Vec::new();
        // The frame's own time step (not the wall clock: a slow frame
        // would age the camera between two frames of a test).
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let cam_moving = self.cam.step(dt);
        self.follow_camera(input);

        if input.project.generation != self.uploaded_gen {
            input.project.upload_all(&mut self.renderer);
            input
                .project
                .upload_platform_sprites(&mut self.renderer, target_of(self.profile));
            self.uploaded_gen = input.project.generation;
            self.rendered = None;
        }
        if self.last_selected.as_deref() != input.selected {
            self.last_selected = input.selected.map(|s| s.to_vec());
            self.flash = input.selected.map(|s| (s.to_vec(), Instant::now()));
        }
        let flashing = self.flashing();

        // Layout: Scene fills the panel; Game letterboxes the console image.
        let avail = ui.available_rect_before_wrap();
        let ppp = ui.ctx().pixels_per_point();
        let (internal, image_rect) = match self.kind {
            ViewKind::Scene => {
                let px = (
                    ((avail.width() * ppp) as u32).max(16),
                    ((avail.height() * ppp) as u32).max(16),
                );
                (px, avail)
            }
            ViewKind::Game => {
                // A browser's picture follows its canvas (issue #47).
                if self.profile == SimProfile::Web && self.play.is_none() {
                    let panel = (
                        ((avail.width() * ppp) as u32).max(16),
                        ((avail.height() * ppp) as u32).max(16),
                    );
                    let (w, h) = self.web_canvas.picture(panel);
                    if (w, h) != self.renderer.internal_size() {
                        self.renderer.set_internal_size(w, h);
                    }
                }
                let (iw, ih) = self.renderer.internal_size();
                let fit = (avail.width() / iw as f32).min(avail.height() / ih as f32);
                let s = if fit * ppp >= 1.0 {
                    (fit * ppp).floor() / ppp
                } else {
                    fit.max(0.05)
                };
                let size = Vec2::new(iw as f32 * s, ih as f32 * s);
                ((iw, ih), Rect::from_center_size(avail.center(), size))
            }
        };

        // Re-render only on change.
        let cam_key = {
            // The overlay camera: its eye and field of view also change
            // with the projection (and with zoom when orthographic).
            let cam = match self.kind {
                ViewKind::Scene => self.camera(input),
                ViewKind::Game => self.cam.camera(),
            };
            let (e, t) = (cam.eye, cam.target);
            [e.x, e.y, e.z, t.x, t.y, t.z, cam.fov_y]
        };
        let key = RenderKey {
            rev: input.rev,
            size: internal,
            generation: input.project.generation,
            cam: cam_key,
            access: (input.access.1.cvd as u8, input.access.1.high_contrast),
            animate: input.animate,
            grid: self.show_grid,
            plain: self.plain_light(),
            flashing,
            lod_preview: input.lod_preview.map(|(path, d)| (path.to_vec(), d)),
            products: input.products.map_or(0, |o| o.key),
            paint: self.brush.version,
            doors: input.doors.clone(),
            cards: input.cards(),
        };
        let size_changed = self.rendered.as_ref().map(|r| r.size) != Some(internal);
        let dynres_live = self
            .quality_settings()
            .is_some_and(|q| q.dynamic_resolution.is_some());
        // The stereo preview (the Game view on the 3DS); Flip alternates
        // the eyes every few frames, so it keeps drawing.
        if self.kind == ViewKind::Game {
            self.renderer.set_stereo_view(self.stereo_view);
            self.renderer.set_stereo_slider(self.stereo_slider);
        }
        let flipping = self.kind == ViewKind::Game
            && self.profile == SimProfile::N3ds
            && self.stereo_view == StereoView::Flip;
        let picture = self.picture_of(input, avail);
        let picture_px = picture.map(|(item, place)| {
            let px = (place.size() * ppp).round();
            (item, (px.x as u16, px.y as u16))
        });
        let picture_changed = picture_px != self.picture;
        self.picture = picture_px;
        // The effects play on, wherever this frame is drawn.
        let scale = self.quality_settings().map_or(1.0, |q| q.particle_scale);
        let quality =
            (self.quality_settings()).unwrap_or(trino_core::quality::QualitySettings::HIGH);
        let effects = self.play.is_none() && {
            let seen = (self.sight(input).eye, scale);
            self.effects.step(input, self.target(), seen, dt)
        };
        if let Some(session) = self.play.as_mut() {
            // Playing: the game updates and draws every frame, fed by the
            // keyboard (unless a text field has focus).
            let dt = session.tick();
            let typing = ui.ctx().egui_wants_keyboard_input();
            // The simulated seats (issue #67), or the replay's frame; a
            // recording takes it.
            session.particle_scale = scale;
            session.quality = quality;
            ui.input(|i| session.step(|k| !typing && i.key_down(k), dt));
            self.surface_drawn = self.surface.ask(&mut self.renderer, Space::WORLD);
            self.surface_rendered = self.surface;
            session.render(&mut *self.renderer);
            self.stats = Stats {
                items: input.resolved.items.len(),
                tris: self.renderer.stats().tris as usize,
                ms: dt * 1000.0,
                frame: self.renderer.stats(),
                lod: crate::budget::LodCounts::default(),
                ao: self.renderer.frame_times().ao_passes > 0,
                post: self.renderer.frame_times().post_passes > 0,
                shadow_tier: self.renderer.shadow_tier(),
                lamps: 0,
                renders: self.stats.renders.wrapping_add(1),
                times: self.renderer.frame_times(),
            };
            if dynres_live {
                self.renderer.report_frame_time((dt * 1e6) as u32);
            }
            self.rendered = None;
            ui.ctx().request_repaint();
        } else if self.rendered.as_ref() != Some(&key)
            || flashing
            || cam_moving
            || self.ao_rendered != self.ao_view
            || self.shadow_rendered != self.shadow_view
            || self.surface_rendered != self.surface
            || self.cvd_rendered != self.cvd_view
            || self.cvd_filter_rendered != self.cvd_filter
            || self.post_rendered != self.post_view
            || self.look_rendered != self.tools.look
            || self.stereo_rendered != (self.stereo_view, self.stereo_slider)
            || dynres_live
            || flipping
            || picture_changed
            || effects
        {
            #[cfg(test)]
            {
                self.drawn_for = format!(
                    "{:?} -> {key:?}, flash {flashing}, camera {cam_moving}, resolution \
                     {dynres_live}, eyes {flipping}, picture {picture_changed}, effects {effects}",
                    self.rendered
                );
            }
            self.ao_rendered = self.ao_view;
            self.shadow_rendered = self.shadow_view;
            self.surface_rendered = self.surface;
            self.cvd_rendered = self.cvd_view;
            self.cvd_filter_rendered = self.cvd_filter;
            self.post_rendered = self.post_view;
            self.look_rendered = self.tools.look;
            self.stereo_rendered = (self.stereo_view, self.stereo_slider);
            self.render(input, internal);
            #[cfg(test)]
            {
                self.pictures += 1;
            }
            if size_changed {
                self.reregister();
            }
            self.register_picture();
            self.rendered = Some(key);
            if dynres_live {
                // Dynamic resolution follows this view's frames (the
                // editor's device times none on the GPU): keep drawing.
                self.renderer
                    .report_frame_time((self.stats.ms * 1000.0) as u32);
                ui.ctx().request_repaint();
            }
        }
        if flashing || cam_moving || flipping || effects {
            ui.ctx().request_repaint();
        }

        // Background behind letterboxing.
        ui.painter()
            .rect_filled(avail, CornerRadius::same(6), c::BG0);
        let response = ui.allocate_rect(avail, Sense::click_and_drag());
        ui.painter().image(
            self.texture,
            image_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );

        let camera = self.camera(input);
        let still = self.camera_was.replace(camera) == Some(camera);
        let proj = Proj::new(&camera, internal, image_rect);
        let painter = ui.painter_at(image_rect.intersect(avail));
        let mouse = response.hover_pos();

        if self.surface_drawn.is_active() {
            let pixel = mouse.and_then(|m| Reading::pixel(m, image_rect, internal));
            let space = self.space();
            self.reading
                .read(&self.renderer, pixel, self.stats.renders, space);
        }

        // Through a camera, a model it does not show is not there to pick.
        let look = self.tools.look;
        let sight = self.through.is_some().then(|| self.sight(input));
        let gone = |i: usize| {
            let item = &input.resolved.items[i];
            let shown = |s: &Sight| s.pick(input, item).is_some();
            look != Look::Colliders && !sight.as_ref().is_none_or(shown)
        };

        // ---- selection + gizmo ------------------------------------------
        let sel_item = input.selected.and_then(|sel| {
            let part = &input.resolved.items[input.resolved.under(sel)];
            part.first().filter(|i| i.owner == sel && !i.from_prefab)
        });
        // The View tool shows no gizmo: its left drag pans.
        let editing = self.kind == ViewKind::Scene;
        let held = self.tools.held(ui);
        self.tools.check(input);
        // The button may have been let go where nobody said so: behind
        // another tab, in another window. A drag does not outlive that.
        let frame = ui.ctx().cumulative_frame_nr();
        let hidden = !self.shown(ui.ctx());
        self.drawn = frame;
        let away = |e: &egui::Event| matches!(e, egui::Event::WindowFocused(false));
        if hidden || ui.input(|i| i.events.iter().any(away)) {
            self.tools.end();
            self.box_start = None;
        }
        // Esc puts back what a drag did, and is nobody else's then (whatever
        // is held with it: Ctrl snaps).
        let esc = |e: &egui::Event| {
            matches!(
                e,
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                }
            )
        };
        if self.tools.dragging() && ui.input(|i| i.events.iter().any(esc)) {
            ui.input_mut(|i| i.events.retain(|e| !esc(e)));
            actions.extend(self.tools.cancel().map(ViewAction::SetTransforms));
            let was = self.tools.cancel_shape(&proj, input, self.cam.target);
            actions.extend(was.map(ViewAction::SetShape));
        }
        // A drag is its own tool's to the end, whatever key is pressed.
        let busy = self.tools.busy();
        let mode = busy.unwrap_or(self.gizmo);
        let hand = self.hand && busy.is_none();
        // The brush has the left button while it is on (issue #372).
        let brushing = self.brush.on && editing && !input.prefab && self.play.is_none() && !hand;
        let shaping = mode == GizmoMode::Shape && !brushing;
        // A part picked in the Kit tab takes the pointer: no handles to hit.
        let placing = input.kit.is_some() && editing && !hand && !brushing && self.play.is_none();
        if placing {
            if let Some(m) = mouse {
                let (from, dir) = proj.ray(m);
                actions.push(ViewAction::KitPointer(from, dir));
            }
            if response.clicked_by(egui::PointerButton::Primary)
                && !ui.input(|i| i.modifiers.alt)
                && let Some(at) = response.interact_pointer_pos()
            {
                let (from, dir) = proj.ray(at);
                actions.push(ViewAction::KitPlace(from, dir));
            }
        }
        let gizmo = if hand || sel_item.is_none() || !editing || shaping || brushing || placing {
            None
        } else {
            self.tools.gizmo(mode, &proj, input)
        };
        // Drag start / update / end. A drag starts once the pointer has
        // moved past egui's threshold: the handle (and the drag's start) is
        // the one under where the button went down, not where the pointer is
        // by then (a quick drag off a thin handle grabbed its neighbour).
        let press = ui.input(|i| i.pointer.press_origin());
        let going = self.tools.dragging();
        let mut over = |at: Option<Pos2>| {
            // (A drag has its handle.)
            let at = at.filter(|_| !going);
            self.tools
                .over(gizmo.as_ref()?, mode, &proj, input, at?, &held)
        };
        let press_handle = over(press);
        let hot = match press_handle {
            None if press.is_none() => over(mouse),
            on => on,
        };
        if let (Some(h), Some(g), Some(m)) = (press_handle, &gizmo, press)
            && response.drag_started_by(egui::PointerButton::Primary)
            && !ui.input(|i| i.modifiers.alt)
        {
            self.tools.begin(g, mode, h, &proj, input, m);
        }
        let hot_handle = self.tools.dragged().or(hot.map(|h| h.0));
        // Delete with the mouse on a path's point is the point's. After a
        // point is taken out, by it or by Ctrl + click, Delete is nobody's,
        // held on or pressed, until the mouse is elsewhere or clicks: the
        // entity's would be the next.
        let typing = ui.ctx().egui_wants_keyboard_input();
        let (down, at, pressed) = ui.input(|i| {
            let down = i.key_down(egui::Key::Delete);
            (down, i.pointer.latest_pos(), i.pointer.any_pressed())
        });
        self.deleting &= down;
        self.deleted_at = self.deleted_at.filter(|was| {
            let near = |at: Pos2| (at - *was).length() <= crate::tools::handle::GRAB_PX;
            !pressed && at.is_some_and(near)
        });
        if (self.deleting || self.deleted_at.is_some()) && !typing {
            no_delete(ui);
        }
        let dots = (shaping && editing && !hand).then(|| {
            // (Asked before: a response asks the same lock as `input`.)
            let starts = response.drag_started_by(egui::PointerButton::Primary);
            let clicked = response.clicked_by(egui::PointerButton::Primary);
            let pointer = ui.input(|i| Mouse {
                press,
                over: mouse,
                at: i.pointer.interact_pos(),
                starts: starts && !i.modifiers.alt,
                down: i.pointer.primary_down(),
                clicked: clicked && !i.modifiers.alt,
                adds: i.modifiers.shift && !i.modifiers.alt,
                removes: i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt,
                delete: !typing && i.events.iter().any(|e| delete(e, false)),
            });
            let about = self.cam.target;
            let (dots, edit) = self.tools.shape(&proj, input, about, &pointer, &held);
            actions.extend(edit.map(ViewAction::SetShape));
            dots
        });
        let on_dot = dots.as_ref().is_some_and(|d| d.on());
        if dots.as_ref().is_some_and(|d| d.deleted()) {
            (self.deleting, self.deleted_at) = (true, at);
            no_delete(ui);
        }
        if let Some(m) = ui.input(|i| i.pointer.interact_pos())
            && let Some(edits) = self.tools.drag(&proj, input, m, &held)
        {
            actions.push(ViewAction::SetTransforms(edits));
        }
        if self.tools.dragging() && !ui.input(|i| i.pointer.primary_down()) {
            self.tools.end();
        }

        let painting = brushing && self.brush.input(ui, &response, &proj, input, &mut actions);
        if !brushing && self.brush.painting() {
            self.brush.forget();
        }

        // ---- camera controls (Unity's Scene view) -----------------------
        if self.kind == ViewKind::Scene && !self.tools.dragging() {
            let (shift, alt, command) =
                ui.input(|i| (i.modifiers.shift, i.modifiers.alt, i.modifiers.command));
            let typing = ui.ctx().egui_wants_keyboard_input();
            let raw = ui.input(|i| i.pointer.motion());
            self.raw_motion |= raw.is_some();
            // Hold RMB on the view to fly: mouselook, WASD along the view,
            // Q/E down/up, Shift is faster, the wheel sets the speed.
            // (Alt + RMB zooms instead.)
            if !self.fly
                && response.hovered()
                && !alt
                && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary))
            {
                self.fly = true;
                // Moving along the view shows nothing in a parallel
                // projection: flying is perspective (as in Unity).
                self.cam.ortho = false;
                ui.memory_mut(|m| m.stop_text_input());
                // Hold the pointer where it is, so a long look never runs
                // into the screen's edge. Only once the window has shown it
                // delivers raw motion: a locked pointer reports no other.
                if self.raw_motion {
                    self.grab(ui.ctx(), true);
                }
            }
            if self.fly
                && !ui.input(|i| i.focused && i.pointer.button_down(egui::PointerButton::Secondary))
            {
                self.fly = false;
                self.grab(ui.ctx(), false);
            }
            // The keys that move the camera: WASD/QE while flying, and the
            // arrows whenever the pointer is over the view (Unity's walk).
            let keys = if typing || command || !(self.fly || response.hovered()) {
                Vec3::ZERO
            } else {
                use egui::Key;
                ui.input(|i| {
                    let k = |key: Key| if i.key_down(key) { 1.0 } else { 0.0 };
                    let mut dir = Vec3::new(
                        k(Key::ArrowRight) - k(Key::ArrowLeft),
                        0.0,
                        k(Key::ArrowUp) - k(Key::ArrowDown),
                    );
                    if self.fly {
                        dir += Vec3::new(
                            k(Key::D) - k(Key::A),
                            k(Key::E) - k(Key::Q),
                            k(Key::W) - k(Key::S),
                        );
                    }
                    dir
                })
            };
            if self.fly {
                // A locked pointer does not move: its raw motion turns the
                // view. A free one (no lock on this system) moves as ever.
                let moved = ui.input(|i| i.pointer.delta());
                let look = if self.grabbed && moved == Vec2::ZERO {
                    raw.unwrap_or(Vec2::ZERO)
                } else {
                    moved
                };
                if look != Vec2::ZERO {
                    self.cam.look(look);
                }
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    self.cam.fly_speed_scroll(scroll);
                    self.speed_note = Some(ui.input(|i| i.time));
                }
                ui.ctx().set_cursor_icon(if self.grabbed {
                    egui::CursorIcon::None
                } else {
                    egui::CursorIcon::Crosshair
                });
                ui.ctx().request_repaint();
            }
            if self.cam.ortho && !self.fly {
                // A parallel view has no "forward" to walk along: the
                // arrows pan it.
                self.cam.fly_stop();
                if keys != Vec3::ZERO {
                    self.cam.pan_keys(Vec2::new(keys.x, keys.z), dt, shift);
                    ui.ctx().request_repaint();
                }
            } else if self.cam.fly_step(keys, dt, shift) {
                ui.ctx().request_repaint();
            }
            let delta = response.drag_delta();
            let (lmb, mmb, rmb) = (
                response.dragged_by(egui::PointerButton::Primary),
                response.dragged_by(egui::PointerButton::Middle),
                response.dragged_by(egui::PointerButton::Secondary) && !self.fly,
            );
            // Alt + left drag orbits; Alt + right drag zooms; the middle
            // button pans, and so do Ctrl + Alt + left drag and a left drag
            // with the View tool.
            let pan = mmb || (lmb && alt && command) || (lmb && self.hand && !alt);
            let orbit = lmb && alt && !command;
            let zoom = rmb && alt;
            // A left drag that starts on empty space (no gizmo handle, no
            // dot, no camera modifier): box select.
            if response.drag_started_by(egui::PointerButton::Primary)
                && !alt
                && !self.hand
                && !painting
                && press_handle.is_none()
                && !on_dot
            {
                self.box_start = press.or(response.interact_pointer_pos());
            }
            if let Some(start) = self.box_start {
                let now = ui.input(|i| i.pointer.interact_pos()).unwrap_or(start);
                let rect = Rect::from_two_pos(start, now);
                painter.rect_filled(rect, CornerRadius::ZERO, c::ACCENT.gamma_multiply(0.12));
                painter.rect_stroke(
                    rect,
                    CornerRadius::ZERO,
                    Stroke::new(1.0, c::ACCENT),
                    egui::StrokeKind::Inside,
                );
                if !ui.input(|i| i.pointer.primary_down()) {
                    self.box_start = None;
                    let items = &input.resolved.items;
                    actions.push(ViewAction::SelectMany(
                        input.index.inside(&proj, items, &gone, rect),
                        shift || command,
                    ));
                }
                ui.ctx().request_repaint();
            }
            if pan {
                self.cam.pan(delta, image_rect.height());
            } else if zoom {
                self.cam.zoom_drag(delta, shift);
            } else if orbit {
                self.cam.orbit(delta);
            }
            if pan || orbit || zoom {
                ui.ctx().set_cursor_icon(if pan {
                    egui::CursorIcon::Grabbing
                } else if zoom {
                    egui::CursorIcon::ZoomIn
                } else {
                    egui::CursorIcon::AllScroll
                });
            } else if self.hand && response.hovered() && !self.fly {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            if response.hovered() && !self.fly {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    self.cam.zoom(scroll);
                    ui.ctx().request_repaint();
                }
            }
            if pan || zoom || orbit {
                ui.ctx().request_repaint();
            }
        } else if self.fly {
            // A gizmo drag took over: let the pointer go.
            self.fly = false;
            self.grab(ui.ctx(), false);
        }

        // ---- picking ------------------------------------------------------
        // (A click on the middle of the Move tool, or on a vertex, is one on
        // what is there: only a drag takes those handles.)
        let handle = hot_handle.filter(|h| !matches!(h, Handle::Free | Handle::Vertex));
        let owner = |i: usize| input.resolved.items[i].owner.clone();
        let under = |view: &Self, pos| view.under(&proj, input, look, &gone, pos);
        // (Nothing is picked of the game running, nor while the view moves:
        // the triangles under the pointer are not gone through each frame.)
        let over = !self.tools.dragging() && hot_handle.is_none() && !on_dot;
        let at = mouse.filter(|_| over && self.play.is_none());
        self.hover = match at {
            Some(at) if still => {
                let key = HoverKey {
                    at,
                    rect: proj.rect,
                    camera,
                    look,
                    profile: self.profile,
                    target: self.target(),
                    content: (input.content, input.resolved.items.len()),
                    chosen: (!self.choice.pins).then_some(input.sel_rev),
                    animate: input.animate,
                    // (What is posed moves with no edit.)
                    frame: (input.animate && input.posed).then_some(input.rev),
                    lod: input.lod_preview.map(|(p, d)| (p.to_vec(), d)),
                };
                let found = match &self.hovered_by {
                    Some((by, found)) if *by == key => *found,
                    _ => under(self, at).next(),
                };
                self.hovered_by = Some((key, found));
                found.map(owner)
            }
            Some(_) => {
                ui.ctx().request_repaint();
                None
            }
            None => None,
        };
        if response.clicked_by(egui::PointerButton::Primary)
            && !painting
            && !on_dot
            && !placing
            && !(self.hand && self.kind == ViewKind::Scene)
            && !ui.input(|i| i.modifiers.alt)
            && let Some(at) = response.interact_pointer_pos()
        {
            let ray = proj.ray(at);
            let before = self.taken.as_ref();
            let again = before.filter(|t| t.again(at, ray, input.selected));
            let additive = ui.input(|i| i.modifiers.shift || i.modifiers.command);
            // One click takes an instance, and the next one, with it selected,
            // the part under the pointer. (Of an instance with a part selected
            // the parts are entities, each with its own.)
            let part = |i: usize| {
                let its = input.selected == Some(&input.resolved.items[i].owner[..]);
                let its = its && input.extra.is_empty() || input.variant;
                let of = || crate::parts::of_item(input.scene, input.lib, input.resolved, i);
                its.then(of).flatten()
            };
            // (Where the click before was, a handle it put there is gone
            // through: only a drag takes it.)
            if handle.is_none() || again.is_some() {
                if additive {
                    let hit = under(self, at).next();
                    actions.push(match hit {
                        Some(i) => ViewAction::ToggleSelect(owner(i)),
                        None => ViewAction::Select(None),
                    });
                    self.taken = None;
                } else {
                    // What a click again goes behind: an instance with its
                    // parts open is one thing, but a variant is its parts.
                    let thing = |i: usize| {
                        let its = owner(i);
                        if input.variant {
                            return part(i).unwrap_or(its);
                        }
                        let of =
                            |o: &&Vec<usize>| its.starts_with(o) && its.get(o.len()) == Some(&0);
                        input.open_at.iter().find(of).cloned().unwrap_or(its)
                    };
                    let took = picking::take(under(self, at), thing, owner, part, again);
                    let path = took.as_ref().map(|(_, path)| path.clone());
                    let taken = |(thing, path)| picking::Taken {
                        at,
                        ray,
                        thing,
                        path,
                    };
                    self.taken = took.map(taken);
                    actions.push(ViewAction::Select(path));
                }
            }
        }

        // ---- overlays -------------------------------------------------------
        // While playing, the Game view shows only the game.
        let playing = self.play.is_some();
        let of = (input.project.generation, input.physics_cells, self.target());
        if editing && (self.show_colliders || look == Look::Colliders) {
            let frame = Frame::new(&painter, &proj, of);
            let key = |i: usize| Body::of(input, i);
            let draw = |p: &egui::Painter, i, _| colliders(p, &proj, input, i);
            let items = Items {
                all: input.resolved.items.len(),
                selected: None,
                held: input.index.parts(),
            };
            let to = (&painter, &self.render_state);
            let shown = (frame, input.content);
            self.collider_marks.show(to, shown, items, key, draw);
            vis_volumes(&painter, &proj, input);
        }
        if editing
            && self.choice.clusters
            && let Some(o) = input.products
        {
            let stroke = Stroke::new(1.0, c::CLUSTER.gamma_multiply(0.8));
            for b in &o.clusters {
                wire_box(&painter, &proj, b, stroke);
            }
        }
        if self.kind == ViewKind::Scene && !playing {
            cameras(
                &painter,
                &proj,
                input,
                self.through.as_ref().map(|t| t.item),
            );
            lights(&painter, &proj, input);
            props(&painter, &proj, input);
        }
        if self.kind == ViewKind::Game
            && let Some(session) = &self.play
            && let Some((ctl, rep)) = session.game.controller_debug()
        {
            let game_proj = Proj::new(&session.game.camera(), internal, image_rect);
            controller_overlay(&painter, &game_proj, &ctl, &rep);
        }
        if self.kind == ViewKind::Scene && self.shadow_view == ShadowView::Debug && !playing {
            shadow_debug(&painter, &proj, input);
        }
        if self.kind == ViewKind::Scene && self.show_convergence && !playing {
            convergence_plane(&painter, &proj, input);
        }
        if let Some(h) = &self.hover
            && Some(h.as_slice()) != input.selected
            && !playing
        {
            let part = input.resolved.under(h);
            let stroke = Stroke::new(1.0, Color32::from_white_alpha(90));
            outline(&painter, &proj, input, part, stroke);
        }
        if !playing {
            // The items of what is selected, one part after the other: a
            // level is often one entity that holds the rest.
            let parts = input.index.parts();
            let mut all = 0;
            let ends: Vec<usize> = parts
                .iter()
                .map(|p| {
                    all += p.len();
                    all
                })
                .collect();
            let nth = |i: usize| {
                let part = ends.partition_point(|end| *end <= i);
                let item = parts[part].end - (ends[part] - i);
                (item, part == 0 && input.selected.is_some())
            };
            let key = |i: usize| {
                let (i, active) = nth(i);
                let item = &input.resolved.items[i];
                Some((item.model.as_ref()?.0, item.matrix, active))
            };
            let draw = |p: &egui::Painter, run: Range<usize>, _| {
                for (i, active) in run.map(nth) {
                    let stroke = match active {
                        true => Stroke::new(1.6, c::ACCENT),
                        false => Stroke::new(1.2, c::ACCENT.gamma_multiply(0.7)),
                    };
                    outline(p, &proj, input, i..i + 1, stroke);
                }
            };
            let of = (of.0, input.index.chosen(), of.2);
            let shown = (Frame::new(&painter, &proj, of), input.content);
            let items = Items {
                all,
                selected: None,
                held: &[],
            };
            let to = (&painter, &self.render_state);
            self.outlines.show(to, shown, items, key, draw);
        }
        if !playing && !self.choice.pins {
            // (Those of what is selected show either way.)
            for path in input
                .selected
                .into_iter()
                .chain(input.extra.iter().map(Vec::as_slice))
            {
                let own = input.resolved.under(path).next();
                if let Some(i) = own.filter(|i| input.resolved.items[*i].owner == path) {
                    markers(&painter, &proj, input, i..i + 1, None);
                }
            }
        } else if !playing {
            let frame = Frame::new(&painter, &proj, of);
            let hover = self.hover.as_deref();
            let first = |path: &[usize]| input.resolved.under(path).next();
            let items = Items {
                all: input.resolved.items.len(),
                selected: input.selected.and_then(first),
                held: input.index.parts(),
            };
            let key = |i: usize| {
                let shown = (input.index.origin(i), pin_of(input, i));
                input.index.is(i, index::PIN).then_some(shown)
            };
            let draw = |p: &egui::Painter, i, to| {
                let hover = hover.filter(|_| to == Into::Frame);
                markers(p, &proj, input, i, hover)
            };
            let to = (&painter, &self.render_state);
            let shown = (frame, input.content);
            self.pin_marks.show(to, shown, items, key, draw);
            if let Some(i) = hover.and_then(first)
                && input.index.is(i, index::PIN)
                && self.pin_marks.pictures(i)
                && let Some(p) = proj.project(input.index.origin(i))
            {
                pin_name(&painter, p, &input.resolved.items[i]);
            }
        }
        if self.kind == ViewKind::Scene
            && let Some(g) = &gizmo
        {
            // (Where the drag has just taken it.)
            let g = self.tools.gizmo(mode, &proj, input).unwrap_or(*g);
            g.draw(&painter, &proj, mode, hot_handle);
            if let Some((_, Some(v))) = hot.filter(|_| !self.tools.dragging()) {
                handle::draw_dot(&painter, &proj, v, c::ACCENT_TEXT);
            }
            // The drag's angle / distance / factor, and the snap notches.
            if let Some(m) = ui.input(|i| i.pointer.interact_pos()) {
                self.tools.feedback(&painter, &proj, m, &held);
            }
        }
        if let Some(dots) = &dots {
            let at = ui.input(|i| i.pointer.interact_pos());
            self.tools.draw_shape(&painter, &proj, dots, at);
        }
        if brushing {
            self.brush.draw(&painter, &proj, mouse);
            self.brush.panel(ui, image_rect);
        }

        if placing && let Some(lines) = input.kit {
            for [a, b] in lines {
                if let (Some(p), Some(q)) = (proj.project(*a), proj.project(*b)) {
                    painter.line_segment([p, q], Stroke::new(1.5, c::ACCENT));
                }
            }
        }

        // ---- drag & drop from the Assets panel ------------------------------
        // (Not `mouse`: while a tile is dragged, no other widget is hovered.)
        if let Some(payload) = response.dnd_hover_payload::<AssetPayload>()
            && let Some(m) = ui.input(|i| i.pointer.interact_pos())
        {
            let dropped = response.dnd_release_payload::<AssetPayload>().is_some();
            // (On a plate of its own: the scene behind may be any color.)
            let note = |at: Pos2, text: String, color: Color32| {
                let font = egui::FontId::proportional(12.0);
                let text = painter.layout_no_wrap(text, font, color);
                let at = at + Vec2::new(12.0, -12.0 - text.size().y);
                let plate = Rect::from_min_size(at, text.size()).expand2(Vec2::new(6.0, 3.0));
                painter.rect_filled(plate, CornerRadius::same(6), c::BG1.gamma_multiply(0.9));
                painter.galley(at, text, color);
            };
            // (Shift: on the model as its material, for a quad that is one.)
            let decal = match &*payload {
                AssetPayload::Material(l) => {
                    let says = input.lib.materials.get(l).is_some_and(|m| m.decal);
                    says && !ui.input(|i| i.modifiers.shift)
                }
                _ => false,
            };
            if let AssetPayload::Material(l) = &*payload
                && decal
            {
                let on = match playing {
                    true => Some(Err("this is the game running: stop it first".to_string())),
                    false => self.decal_at(&proj, input, m, l),
                };
                match on {
                    Some(Ok(drop)) => {
                        let also = match drop.make_static {
                            Some(_) => ", which becomes static",
                            None => "",
                        };
                        let on = &drop.on;
                        note(
                            m,
                            format!(
                                "{} decal {l} on {on}{also} (Shift: as its material)",
                                icon::PALETTE
                            ),
                            c::ACCENT_TEXT,
                        );
                        if dropped {
                            let entity = Box::new(drop.entity);
                            actions.push(ViewAction::AddDecal(entity, drop.make_static));
                        }
                    }
                    Some(Err(why)) => {
                        note(m, format!("{} {why}", icon::WARNING), c::WARN);
                        if dropped {
                            actions.push(ViewAction::Refused(why));
                        }
                    }
                    None => note(m, "Drop it on a surface".into(), c::TEXT_WEAK),
                }
            } else if let AssetPayload::Material(l) = &*payload {
                // Alt: every submesh of the model.
                let whole = ui.input(|i| i.modifiers.alt);
                let on = match playing {
                    true => Some(Err("this is the game running: stop it first".to_string())),
                    false => self.surface_at(&proj, input, m, whole),
                };
                match on {
                    Some(Ok(target)) => {
                        let stroke = Stroke::new(1.5, c::MATERIAL);
                        let part = input.resolved.under(&target.path);
                        outline(&painter, &proj, input, part, stroke);
                        let on = target.label(input.scene);
                        note(m, format!("{} {l} on {on}", icon::PALETTE), c::ACCENT_TEXT);
                        if dropped {
                            actions.push(ViewAction::PutMaterial(target, l.clone()));
                        }
                    }
                    Some(Err(why)) => {
                        note(m, format!("{} {why}", icon::WARNING), c::WARN);
                        if dropped {
                            actions.push(ViewAction::Refused(why));
                        }
                    }
                    None => note(m, "Drop it on a model".into(), c::TEXT_WEAK),
                }
            } else {
                let at = gizmo::drop_point(&proj, m, &self.cam);
                if let Some(p) = proj.project(at) {
                    painter.circle(
                        p,
                        7.0,
                        c::ACCENT.gamma_multiply(0.4),
                        Stroke::new(1.5, c::ACCENT),
                    );
                    let text = format!("{} {}", icon::PLUS, payload.label());
                    note(p, text, c::ACCENT_TEXT);
                }
                if dropped {
                    actions.push(ViewAction::Drop((*payload).clone(), at));
                }
            }
        }

        // ---- floating toolbar + widgets -------------------------------------
        self.toolbar(ui, avail, input, &mut actions);
        if self.kind == ViewKind::Game && self.play.is_some() {
            self.play_bar(ui, avail, input, &mut actions);
        }
        if self.kind == ViewKind::Scene {
            let center = Pos2::new(avail.max.x - 48.0, avail.min.y + 52.0);
            if let Some(event) = gizmo::axis_widget(ui, &proj, center, self.cam.ortho) {
                match event {
                    // Click an axis to look from it, again for the other side.
                    AxisEvent::Snap(axis) => {
                        self.cam.snap_to_axis(axis);
                    }
                    // (The widget is small: it turns faster than a drag
                    // in the view.)
                    AxisEvent::Orbit(delta) => {
                        self.cam.orbit_by(delta, crate::gizmo::WIDGET_ORBIT_PER_PX)
                    }
                    AxisEvent::ToggleOrtho => self.cam.ortho = !self.cam.ortho,
                }
                ui.ctx().request_repaint();
            }
        }
        // (Moved by hand in this frame: the banner goes with the next one.)
        if let Some(t) = &self.through
            && through_banner(ui, avail, t.name())
        {
            actions.push(ViewAction::LookThrough(None));
        }
        if let Some((i, place)) = picture {
            let item = &input.resolved.items[i];
            let texture = self.picture_texture.map(|t| t.0);
            if picture_card(ui, place, item, texture) {
                let camera = carried::camera_at(input.resolved, i);
                actions.push(ViewAction::LookThrough(Some(camera)));
            }
        }
        let stats = format!(
            "{}  {}   {}  {}   {:.1} ms   {}×{}",
            icon::CUBE,
            self.stats.items,
            icon::TRIANGLE,
            self.stats.tris,
            self.stats.ms,
            internal.0,
            internal.1
        );
        painter.text(
            Pos2::new(avail.min.x + 10.0, avail.max.y - 10.0),
            egui::Align2::LEFT_BOTTOM,
            stats,
            egui::FontId::monospace(11.0),
            Color32::from_white_alpha(120),
        );
        if self.surface.view.is_active() {
            // (Over the line above, or the bar of what plays.)
            let bar = match &self.play {
                None => 26.0,
                Some(s) => 46.0 + if s.replay.is_some() { 28.0 } else { 0.0 },
            };
            let area = Rect::from_min_max(avail.min, avail.max - Vec2::new(0.0, bar));
            show_legend(ui, area, self.surface, self.surface_drawn, &self.reading);
        }
        // The fly speed, for a moment after the wheel changed it (Unity
        // shows its camera speed the same way).
        if let Some(at) = self.speed_note {
            let age = ui.input(|i| i.time) - at;
            if age < 1.2 {
                let alpha = (1.0 - (age as f32 - 0.8).max(0.0) / 0.4).clamp(0.0, 1.0);
                let pos = Pos2::new(avail.center().x, avail.max.y - 28.0);
                let text = format!("{}  {:.1} m/s", icon::GAUGE, self.cam.fly_speed);
                let galley = painter.layout_no_wrap(
                    text,
                    egui::FontId::proportional(13.0),
                    c::TEXT.gamma_multiply(alpha),
                );
                let rect = Rect::from_center_size(pos, galley.size() + Vec2::new(18.0, 8.0));
                painter.rect_filled(
                    rect,
                    CornerRadius::same(6),
                    c::BG1.gamma_multiply(0.86 * alpha),
                );
                painter.galley(rect.min + Vec2::new(9.0, 4.0), galley, c::TEXT);
                ui.ctx().request_repaint();
            } else {
                self.speed_note = None;
            }
        }
        if self.kind == ViewKind::Game && self.show_budget {
            let collision = self.collision_line(input);
            // Panel-wide painter: the overlay sits over the letterbox area
            // when there is room, never clipped by the game image.
            let lines = self.budget_overlay(
                &ui.painter_at(avail),
                avail,
                input.budgets.map(|b| (b, input.ships)),
                input.tmem,
                input.audio,
                input.memory.as_ref().map(|(p, g)| (*p, g.as_ref())),
                collision,
            );
            if let Some(lines) = lines {
                let hud = ui
                    .interact(lines, ui.id().with("budget-hud"), egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Open the platform budget: each reason lists its entities");
                if hud.clicked() {
                    actions.push(ViewAction::OpenBudget);
                }
            }
        }

        // ---- keyboard (when hovered) ------------------------------------------
        // (Not while flying: WASD/QE steer the camera then.)
        if response.hovered()
            && self.kind == ViewKind::Scene
            && !self.fly
            && !ui.ctx().egui_wants_keyboard_input()
        {
            use egui::Key;
            let (q, w, e, r, t, f, g, lamp, pin, n1, n3, n5, n7, ctrl) = ui.input(|i| {
                (
                    i.key_pressed(Key::Q),
                    i.key_pressed(Key::W),
                    i.key_pressed(Key::E),
                    i.key_pressed(Key::R),
                    i.key_pressed(Key::T),
                    i.key_pressed(Key::F),
                    i.key_pressed(Key::G),
                    i.key_pressed(Key::L),
                    i.key_pressed(Key::I),
                    i.key_pressed(Key::Num1),
                    i.key_pressed(Key::Num3),
                    i.key_pressed(Key::Num5),
                    i.key_pressed(Key::Num7),
                    i.modifiers.command,
                )
            });
            if !ctrl {
                // Unity's tool keys: Q view, W move, E rotate, R scale; T
                // is its Rect tool's, here the Shape tool's.
                if q {
                    self.hand = true;
                }
                for (pressed, mode) in [
                    (w, GizmoMode::Translate),
                    (e, GizmoMode::Rotate),
                    (r, GizmoMode::Scale),
                    (t, GizmoMode::Shape),
                ] {
                    if pressed {
                        self.gizmo = mode;
                        self.hand = false;
                    }
                }
                if lamp {
                    self.choice.level_lights ^= true;
                }
                if pin {
                    self.choice.pins ^= true;
                }
                if g {
                    self.show_grid = !self.show_grid;
                }
            }
            if f && !ctrl {
                match input.selected {
                    Some(sel) => self.focus_on(input, sel),
                    None => self.cam.focus(Vec3::new(0.0, 0.5, 0.0), 6.0),
                }
            }
            // Numpad-style views (Ctrl: the opposite side); 5 switches the
            // projection. egui reads the numpad digits as the top-row ones.
            for (pressed, front, back) in [(n1, 2, 5), (n3, 0, 3), (n7, 1, 4)] {
                if pressed {
                    let (yaw, pitch) =
                        gizmo::axis_view(if ctrl { back } else { front }, self.cam.yaw);
                    self.cam.view_from(yaw, pitch);
                }
            }
            if n5 {
                self.cam.ortho = !self.cam.ortho;
            }
        }
        actions
    }

    /// The budget's collision line (it bakes the scene's physics to weigh
    /// them), made again when the scene changes.
    fn collision_line(&mut self, input: &ViewInput) -> Option<(String, crate::budget::Level)> {
        let of = (input.content, self.target());
        if self.collision.as_ref().is_none_or(|c| c.0 != of) {
            let line = crate::budget::collision_line(input.resolved, input.project, of.1);
            self.collision = Some((of, line));
        }
        self.collision.as_ref().and_then(|c| c.1.clone())
    }

    /// Console budget panel (top right of the Game view).
    #[allow(clippy::too_many_arguments)]
    fn budget_overlay(
        &self,
        painter: &egui::Painter,
        avail: Rect,
        budgets: Option<(&crate::budget::Budgets, crate::budget::Ships)>,
        tmem: Option<&std::collections::BTreeMap<u32, Option<u32>>>,
        audio: Option<&crate::audio::Totals>,
        memory: Option<(&[trino_asset_pipeline::memory::MemoryPlan], &[String])>,
        collision: Option<(String, crate::budget::Level)>,
    ) -> Option<Rect> {
        let ships = budgets.map_or(crate::budget::Ships::ALL, |b| b.1);
        let budgets = budgets.map(|b| b.0);
        let caps = *self.renderer.caps();
        let mut rows = crate::budget::rows(&self.stats.frame, &caps, &self.stats.lod);
        // The scene budget is the scene camera's: not while playing.
        let budgets = budgets.filter(|_| self.play.is_none());
        let target = self.target();
        if let Some(b) = budgets {
            let n64 = if target.base() == Target::N64 {
                target
            } else {
                Target::N64
            };
            crate::budget::use_rsp_split(&mut rows, crate::budget::budget_of(b, n64));
        }
        // The console's two tiers side by side (issue #54): the scene on
        // the base console and on its expanded tier, then the active tier's
        // RAM and the hardware it assumes.
        let tiers = budgets.and_then(|b| crate::budget::tier_table(b, target));
        let tier_lines: Vec<(String, Color32)> = budgets
            .zip(tiers.as_ref())
            .map(|(b, table)| {
                let share = table.ram[usize::from(self.tier.is_expanded())];
                let ram =
                    trino_scene::budget::ram_line(crate::budget::budget_of(b, target)).map(|t| {
                        let color = if share > 1.0 {
                            c::ERROR
                        } else if share > 0.75 {
                            c::WARN
                        } else {
                            c::TEXT_WEAK
                        };
                        (t, color)
                    });
                let hardware =
                    trino_scene::budget::hardware_line(target).map(|t| (t, c::TEXT_FAINT));
                ram.into_iter().chain(hardware).collect()
            })
            .unwrap_or_default();
        // What the scene's groups take of the console's RAM left for assets
        // (issue #56): the Memory tab's bar for this tier, in one line.
        let console = match self.profile {
            SimProfile::N64 => Some(trino_asset_pipeline::Platform::N64),
            SimProfile::N3ds => Some(trino_asset_pipeline::Platform::N3ds),
            _ => None,
        };
        let assets_ram = memory.zip(console).and_then(|((plans, groups), console)| {
            let plan = plans
                .iter()
                .find(|p| p.platform == console && p.tier == self.tier)?;
            let refs: Vec<&str> = groups.iter().map(String::as_str).collect();
            let (line, level) = crate::budget::assets_ram_line(target.label(), plan, &refs);
            let color = match level {
                crate::budget::Level::Ok => c::TEXT_WEAK,
                crate::budget::Level::Near => c::WARN,
                crate::budget::Level::Over => c::ERROR,
            };
            Some((line, color))
        });
        let tier_lines: Vec<(String, Color32)> = tier_lines.into_iter().chain(assets_ram).collect();
        let tier_h = 15.0;
        let summary = self.stats.lod.summary();
        let row_h = 18.0;
        // Per platform: the N64 frame (CPU vs RSP, why draws miss the fast
        // path), the 3DS triangles, and draws sent for nothing.
        let tmem = |id: trino_core::SpriteId| tmem.and_then(|t| t.get(&id.0).copied().flatten());
        // Simulating a browser: first what this view just drew (calls,
        // pipeline changes, GPU memory), the scene estimate after.
        let measured = (self.profile == SimProfile::Web).then(|| {
            let m = self.renderer.sprite_memory();
            (
                crate::budget::web_measured_line(
                    &self.renderer.frame_times(),
                    m.bytes,
                    self.renderer.resident_mesh_bytes(),
                ),
                crate::budget::Level::Ok,
            )
        });
        // The profile's audio (issue #53): storage, RAM, streams.
        let platform = match self.profile {
            SimProfile::N64 => trino_asset_pipeline::Platform::N64,
            SimProfile::N3ds => trino_asset_pipeline::Platform::N3ds,
            SimProfile::Web => trino_asset_pipeline::Platform::Web,
            _ => trino_asset_pipeline::Platform::Pc,
        };
        let audio = audio.map(|t| {
            let pt = t.of(platform);
            (
                crate::audio::budget_line(pt, platform),
                if pt.errors > 0 {
                    crate::budget::Level::Over
                } else {
                    crate::budget::Level::Ok
                },
            )
        });
        // The PC's and the Web's quality (#55): preset, the 3D's live scale.
        let quality = self.quality_settings().map(|q| {
            (
                crate::budget::quality_line(&q, self.render_scale()),
                crate::budget::Level::Ok,
            )
        });
        let stereo = budgets
            .and_then(|b| self.stereo_hud_line(b))
            .map(|t| (t, crate::budget::Level::Ok));
        let platform_lines = measured
            .into_iter()
            .chain(quality)
            .chain(audio)
            .chain(stereo)
            .chain(
                budgets
                    .map(|b| crate::budget::platform_lines_on(b, &tmem, self.target(), ships))
                    .unwrap_or_default(),
            )
            .chain(collision.filter(|_| self.play.is_none()))
            .map(|(t, l)| {
                let color = match l {
                    crate::budget::Level::Ok if t.starts_with("N64") => c::OK,
                    crate::budget::Level::Ok => c::TEXT_WEAK,
                    crate::budget::Level::Near => c::WARN,
                    crate::budget::Level::Over => c::ERROR,
                };
                (t, color)
            });
        let platform_lines: Vec<(String, Color32)> =
            tier_lines.into_iter().chain(platform_lines).collect();
        // As wide as the longest platform line (the PC GPU and 3DS lines
        // name a reason), at least 210 px and never past the view.
        let font = egui::FontId::proportional(10.5);
        let mono = egui::FontId::monospace(10.5);
        let text_w = |t: &str, font: &egui::FontId| {
            painter
                .layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE)
                .size()
                .x
        };
        // The tier table's columns: its labels, then each tier's values
        // under its name.
        let columns = tiers.as_ref().map(|table| {
            let label = table
                .rows
                .iter()
                .map(|r| text_w(r.0, &font))
                .fold(0.0f32, f32::max);
            let col = |i: usize| {
                table
                    .rows
                    .iter()
                    .map(|r| text_w(if i == 0 { &r.1 } else { &r.2 }, &mono))
                    .chain([text_w(table.targets[i].label(), &font)])
                    .fold(0.0f32, f32::max)
            };
            (label, col(0), col(1))
        });
        let widest = platform_lines
            .iter()
            .map(|(t, _)| t.as_str())
            .chain(summary.as_deref())
            .map(|t| text_w(t, &font))
            .chain(columns.map(|(l, a, b)| l + a + b + 24.0))
            .fold(0.0f32, f32::max);
        let w = crate::budget::hud_width(widest, avail.width());
        let table_h = tiers
            .as_ref()
            .map_or(0.0, |t| (t.rows.len() + 1) as f32 * tier_h + 4.0);
        let extra = table_h
            + if summary.is_some() { row_h } else { 0.0 }
            + platform_lines.len() as f32 * row_h;
        let rect = Rect::from_min_size(
            Pos2::new(avail.max.x - w - 10.0, avail.min.y + 50.0),
            Vec2::new(w, 24.0 + rows.len() as f32 * row_h + extra),
        );
        painter.rect_filled(rect, CornerRadius::same(6), c::BG1.gamma_multiply(0.88));
        painter.text(
            rect.min + Vec2::new(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            format!("{} budget", self.target_label()),
            egui::FontId::proportional(11.5),
            c::TEXT_WEAK,
        );
        for (i, row) in rows.iter().enumerate() {
            let y = rect.min.y + 24.0 + i as f32 * row_h;
            let color = match row.level {
                crate::budget::Level::Ok => c::OK,
                crate::budget::Level::Near => c::WARN,
                crate::budget::Level::Over => c::ERROR,
            };
            let value = if row.limit == u64::MAX {
                format!("{}{}", row.used, row.unit)
            } else {
                format!("{}{} / {}{}", row.used, row.unit, row.limit, row.unit)
            };
            painter.text(
                Pos2::new(rect.min.x + 8.0, y),
                egui::Align2::LEFT_TOP,
                row.label,
                egui::FontId::proportional(11.0),
                c::TEXT,
            );
            painter.text(
                Pos2::new(rect.max.x - 8.0, y),
                egui::Align2::RIGHT_TOP,
                value,
                egui::FontId::monospace(10.5),
                color,
            );
            if row.limit != u64::MAX {
                let bar = Rect::from_min_size(
                    Pos2::new(rect.min.x + 8.0, y + 13.0),
                    Vec2::new(w - 16.0, 2.0),
                );
                painter.rect_filled(bar, CornerRadius::ZERO, c::BORDER);
                let filled = Rect::from_min_size(
                    bar.min,
                    Vec2::new(bar.width() * row.fraction().min(1.0), 2.0),
                );
                painter.rect_filled(filled, CornerRadius::ZERO, color);
            }
        }
        let mut y = rect.max.y - extra + 2.0;
        if let Some((table, (_, _, b))) = tiers.as_ref().zip(columns) {
            // Right-aligned value columns, the active tier's brighter.
            let right = [rect.max.x - 8.0 - b - 12.0, rect.max.x - 8.0];
            for (i, t) in table.targets.iter().enumerate() {
                painter.text(
                    Pos2::new(right[i], y),
                    egui::Align2::RIGHT_TOP,
                    t.label(),
                    font.clone(),
                    if *t == target {
                        c::ACCENT_TEXT
                    } else {
                        c::TEXT_FAINT
                    },
                );
            }
            y += tier_h;
            for (label, base, expanded) in &table.rows {
                painter.text(
                    Pos2::new(rect.min.x + 8.0, y),
                    egui::Align2::LEFT_TOP,
                    *label,
                    font.clone(),
                    c::TEXT_WEAK,
                );
                for (i, v) in [base, expanded].into_iter().enumerate() {
                    painter.text(
                        Pos2::new(right[i], y),
                        egui::Align2::RIGHT_TOP,
                        v,
                        mono.clone(),
                        if table.targets[i] == target {
                            c::TEXT
                        } else {
                            c::TEXT_WEAK
                        },
                    );
                }
                y += tier_h;
            }
            y += 4.0;
        }
        // The platform lines' area: clickable (they come from the scene's
        // budget, whose Inspector section names each reason's entities).
        let lines = (!platform_lines.is_empty()).then(|| {
            Rect::from_min_size(
                Pos2::new(rect.min.x, y),
                Vec2::new(w, platform_lines.len() as f32 * row_h),
            )
        });
        for (text, color) in platform_lines {
            painter.text(
                Pos2::new(rect.min.x + 8.0, y),
                egui::Align2::LEFT_TOP,
                text,
                egui::FontId::proportional(10.5),
                color,
            );
            y += row_h;
        }
        if let Some(text) = summary {
            painter.text(
                Pos2::new(rect.min.x + 8.0, y),
                egui::Align2::LEFT_TOP,
                text,
                egui::FontId::proportional(10.5),
                c::TEXT_WEAK,
            );
        }
        lines
    }

    /// The Game view's bar while playing here (issue #67): record, replay a
    /// recording with its scrubber, and the simulated local players.
    fn play_bar(
        &mut self,
        ui: &mut egui::Ui,
        avail: Rect,
        input: &ViewInput,
        actions: &mut Vec<ViewAction>,
    ) {
        let Some(session) = self.play.as_mut() else {
            return;
        };
        let replaying = session.replay.is_some();
        let h = if replaying { 62.0 } else { 34.0 };
        let rect = Rect::from_min_size(
            Pos2::new(avail.min.x + 8.0, avail.max.y - h - 8.0),
            Vec2::new((avail.width() - 16.0).max(120.0), h),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        egui::Frame::new()
            .fill(c::BG1.gamma_multiply(0.9))
            .stroke(Stroke::new(1.0, c::BORDER))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(6, 3))
            .show(&mut child, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    match session.recorded() {
                        Some(n) => {
                            if ui
                                .add(egui::Button::new(
                                    RichText::new(format!("{}  Save ({n})", icon::STOP))
                                        .color(c::ERROR),
                                ))
                                .on_hover_text("Stop recording and save it under recordings/")
                                .clicked()
                                && let Some(bytes) = session.end_recording()
                            {
                                actions.push(ViewAction::SaveRecording(bytes));
                            }
                        }
                        None if !replaying
                            && ui
                                .button(
                                    RichText::new(format!("{}  Rec", icon::RECORD)).color(c::ERROR),
                                )
                                .on_hover_text(
                                    "Play again from the scene's start, recording the input \
                                     (TRINO_RECORD's format: cargo xtask replay dump / run)",
                                )
                                .clicked() =>
                        {
                            actions.push(ViewAction::RecordPlay);
                        }
                        None => {}
                    }
                    let files = crate::play::recordings(&input.project.root);
                    ui.menu_button(format!("{}  Replay", icon::FILM_STRIP), |ui| {
                        if files.is_empty() {
                            ui.label(RichText::new("No recordings yet (Rec)").color(c::TEXT_WEAK));
                        }
                        for f in files.iter().take(12) {
                            let name = f
                                .file_name()
                                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                            if ui.button(name).clicked() {
                                actions.push(ViewAction::ReplayFile(f.clone()));
                                ui.close();
                            }
                        }
                    });
                    ui.separator();
                    // The simulated local players (a replay plays its own).
                    let sim = &mut session.players;
                    if !replaying {
                        ui.label(RichText::new(icon::USERS).color(c::TEXT_WEAK));
                        egui::ComboBox::from_id_salt("play-players")
                            .width(84.0)
                            .selected_text(format!(
                                "{} player{}",
                                sim.count,
                                if sim.count > 1 { "s" } else { "" }
                            ))
                            .show_ui(ui, |ui| {
                                for n in 1..=4u8 {
                                    ui.selectable_value(
                                        &mut sim.count,
                                        n,
                                        format!("{n} player{}", if n > 1 { "s" } else { "" }),
                                    );
                                }
                            })
                            .response
                            .on_hover_text(
                                "Local players the game gets (Platform::players): one takes the \
                             whole keyboard; more split it (P1 WASD + F G R T, P2 arrows + \
                             K L I O) and seats 3–4 are bots or idle pads",
                            );
                        if sim.count > 1 {
                            for seat in 2..sim.count as usize {
                                egui::ComboBox::from_id_salt(("play-seat", seat))
                                    .width(110.0)
                                    .selected_text(format!(
                                        "P{} {}",
                                        seat + 1,
                                        sim.seats[seat].label()
                                    ))
                                    .show_ui(ui, |ui| {
                                        for m in crate::play::SeatMode::ALL {
                                            ui.selectable_value(&mut sim.seats[seat], m, m.label());
                                        }
                                    });
                            }
                        }
                    }
                    // Each seat's input as the game sees it this frame.
                    let players = match &session.replay {
                        Some(r) => r.players().copied().unwrap_or_default(),
                        None => *trino_core::Platform::players(&session.platform),
                    };
                    for i in 0..4 {
                        if !players.is_connected(i) {
                            continue;
                        }
                        let p = &players.players[i];
                        let held: Vec<String> = trino_core::Button::ALL
                            .iter()
                            .filter(|b| p.is_down(**b))
                            .map(|b| format!("{b:?}"))
                            .collect();
                        let moving = p.stick.x != 0.0 || p.stick.y != 0.0;
                        let text = format!(
                            "P{} {}{}",
                            i + 1,
                            if moving { icon::JOYSTICK } else { "" },
                            held.join("+")
                        );
                        theme::pill(
                            ui,
                            text.trim_end(),
                            c::ACCENT,
                            c::ACCENT.gamma_multiply(0.12),
                        );
                    }
                });
                if let Some(r) = &mut session.replay {
                    let total = r.frames.len() as u32;
                    let mut target = None;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if theme::icon_button(ui, icon::SKIP_BACK, "Back to the start").clicked() {
                            target = Some(0);
                        }
                        let glyph = if r.playing { icon::PAUSE } else { icon::PLAY };
                        if theme::icon_button(ui, glyph, "Play / pause the replay").clicked() {
                            r.playing = !r.playing;
                        }
                        if theme::icon_button(ui, icon::CARET_RIGHT, "One frame").clicked() {
                            target = Some(r.pos + 1);
                        }
                        let mut pos = r.pos;
                        let slider = ui.add(
                            theme::view_slider(&mut pos, 0..=total)
                                .show_value(false)
                                .trailing_fill(true),
                        );
                        if slider.changed() {
                            r.playing = false;
                            target = Some(pos);
                        }
                        ui.label(RichText::new(format!("{} / {total}", r.pos)).monospace());
                        let (text, color) = match (r.other_start, r.diverged) {
                            (true, _) => ("another start state".to_string(), c::WARN),
                            (_, Some(d)) => (format!("diverged at frame {}", d.frame), c::ERROR),
                            _ => (format!("{} hashes match", r.checked), c::PLAY),
                        };
                        theme::pill(ui, &text, color, color.gamma_multiply(0.12));
                        ui.label(
                            RichText::new(format!(
                                "{} · {} player{}",
                                r.name,
                                r.header.players,
                                if r.header.players > 1 { "s" } else { "" }
                            ))
                            .color(c::TEXT_WEAK),
                        );
                    });
                    if let Some(t) = target {
                        // Scrubbing pauses: the frame stays put to look at.
                        if let Some(r) = &mut session.replay {
                            r.playing = false;
                        }
                        session.seek(t);
                    }
                }
            });
    }

    fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        avail: Rect,
        input: &ViewInput,
        actions: &mut Vec<ViewAction>,
    ) {
        let rect = Rect::from_min_size(
            avail.min + Vec2::new(8.0, 8.0),
            Vec2::new(avail.width() - 120.0, 34.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        egui::Frame::new()
            .fill(c::BG1.gamma_multiply(0.86))
            .stroke(Stroke::new(1.0, c::BORDER))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(6, 3))
            .show(&mut child, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    match self.kind {
                        ViewKind::Scene => {
                            // Unity's tools, on Unity's keys.
                            if theme::toggle_icon(
                                ui,
                                self.hand,
                                icon::HAND,
                                "View tool (Q): drag to pan",
                            )
                            .clicked()
                            {
                                self.hand = true;
                            }
                            for (mode, glyph, tip) in [
                                (
                                    GizmoMode::Translate,
                                    icon::ARROWS_OUT_CARDINAL,
                                    "Move tool (W)",
                                ),
                                (GizmoMode::Rotate, icon::ARROW_CLOCKWISE, "Rotate tool (E)"),
                                (GizmoMode::Scale, icon::CORNERS_OUT, "Scale tool (R)"),
                                (GizmoMode::Shape, icon::POLYGON, SHAPE_TIP),
                            ] {
                                if theme::toggle_icon(
                                    ui,
                                    !self.hand && !self.brush.on && self.gizmo == mode,
                                    glyph,
                                    tip,
                                )
                                .clicked()
                                {
                                    self.gizmo = mode;
                                    self.hand = false;
                                    self.brush.on = false;
                                }
                            }
                            ui.separator();
                            // (Before the grid, the colliders, the clips, the
                            // effects.)
                            if self.tools.toolbar(ui, self.gizmo, 5) {
                                actions.push(ViewAction::SaveSnapSteps);
                            }
                            if theme::toggle_icon(ui, self.show_grid, icon::GRID_FOUR, "Grid (G)")
                                .clicked()
                            {
                                self.show_grid = !self.show_grid;
                            }
                            if theme::toggle_icon(
                                ui,
                                self.show_colliders,
                                icon::BOUNDING_BOX,
                                "Colliders (green = solid, yellow = trigger)",
                            )
                            .clicked()
                            {
                                self.show_colliders = !self.show_colliders;
                            }
                            // (No room for them in a narrow window: View ›
                            // Level lights, Pins of empty entities.)
                            for (on, glyph, name, tip) in [
                                (
                                    &mut self.choice.level_lights,
                                    icon::SUN,
                                    "Level lights",
                                    "Level lights (L): off, a plain light at the camera",
                                ),
                                (
                                    &mut self.choice.pins,
                                    icon::MAP_PIN,
                                    "Pins",
                                    "Pins of empty entities (I)",
                                ),
                            ] {
                                if ui.available_width() >= 33.0 {
                                    let r = theme::toggle_icon(ui, *on, glyph, tip);
                                    r.widget_info(|| {
                                        let kind = egui::WidgetType::Checkbox;
                                        egui::WidgetInfo::selected(kind, true, *on, name)
                                    });
                                    *on ^= r.clicked();
                                }
                            }
                            if theme::toggle_icon(
                                ui,
                                input.animate,
                                icon::FILM_STRIP,
                                "Preview animations",
                            )
                            .clicked()
                            {
                                actions.push(ViewAction::ToggleAnimate);
                            }
                            let on = input.animate && input.effects;
                            let tip = "Preview particle effects (with the animations)";
                            // (No room for it in a narrow window: View › Preview
                            // particle effects.)
                            let room = ui.available_width() >= 33.0;
                            let clicked = room && {
                                let r = theme::toggle_icon(ui, on, icon::SPARKLE, tip);
                                r.widget_info(|| {
                                    let kind = egui::WidgetType::Button;
                                    egui::WidgetInfo::selected(kind, true, on, "Play effects")
                                });
                                r.clicked()
                            };
                            if clicked {
                                // (On, they play: whatever held them back.)
                                if input.animate || !input.effects {
                                    actions.push(ViewAction::ToggleEffects);
                                }
                                if !input.animate {
                                    actions.push(ViewAction::ToggleAnimate);
                                }
                            }
                            // (No room for it in a narrow window: B, or View ›
                            // Paint brush.)
                            if ui.available_width() >= 33.0 {
                                let on = self.brush.on;
                                let tip = "Paint brush (B): masks on the selected instances, or a lawn's plants";
                                let r = theme::toggle_icon(ui, on, icon::PAINT_BRUSH, tip);
                                r.widget_info(|| {
                                    let kind = egui::WidgetType::Checkbox;
                                    egui::WidgetInfo::selected(kind, true, on, "Paint brush")
                                });
                                if r.clicked() {
                                    self.brush.on = !on;
                                    self.hand = false;
                                }
                            }
                            // The AO menu, when the toolbar has room for it and
                            // the two buttons after it (narrow windows: View ›
                            // Ambient occlusion).
                            let room = ui.available_width() >= 3.0 * 33.0 + 12.0;
                            let color = if self.ao_view == AoView::Off {
                                c::TEXT_WEAK
                            } else {
                                c::ACCENT_TEXT
                            };
                            let menu = room.then(|| {
                                ui.menu_button(
                                    RichText::new(icon::CIRCLE_HALF_TILT)
                                        .size(15.0)
                                        .color(color),
                                    |ui| {
                                        if ao_menu(ui, &mut self.ao_view) {
                                            self.rendered = None;
                                        }
                                    },
                                )
                            });
                            if let Some(menu) = menu {
                                menu.response.on_hover_text(format!(
                                    "Ambient occlusion: {} ({})",
                                    ao_view_label(self.ao_view),
                                    if self.stats.ao {
                                        "drawn in this view"
                                    } else {
                                        "not drawn: the scene has none, or it is off"
                                    }
                                ));
                            }
                            // The shadows' menu, with room for it too
                            // (else View › Shadow view).
                            let room = ui.available_width() >= 3.0 * 33.0 + 12.0;
                            let color = if self.shadow_view == ShadowView::Off {
                                c::TEXT_WEAK
                            } else {
                                c::ACCENT_TEXT
                            };
                            let menu = room.then(|| {
                                ui.menu_button(
                                    RichText::new(icon::SUN_HORIZON).size(15.0).color(color),
                                    |ui| {
                                        if shadow_menu(ui, &mut self.shadow_view) {
                                            self.rendered = None;
                                        }
                                    },
                                )
                            });
                            if let Some(menu) = menu {
                                menu.response
                                    .on_hover_text(shadow_hover(self.shadow_view, &self.stats));
                            }
                            // What the picture is made of (else View ›
                            // Surface view).
                            if ui.available_width() >= 3.0 * 33.0 + 12.0 {
                                self.surface_button(ui);
                            }
                            // The two view buttons, each while the bar has
                            // room for it before the axis widget (a narrow
                            // view: F, and GameObject › Game Camera › Look
                            // Through).
                            const BUTTON: f32 = 33.0;
                            if ui.available_width() >= BUTTON + 10.0 {
                                ui.separator();
                                if theme::icon_button(ui, icon::CROSSHAIR, "Frame selection (F)")
                                    .clicked()
                                {
                                    match input.selected {
                                        Some(sel) => self.focus_on(input, sel),
                                        None => self.cam.focus(Vec3::new(0.0, 0.5, 0.0), 6.0),
                                    }
                                }
                            }
                            if ui.available_width() >= BUTTON
                                && theme::icon_button(
                                    ui,
                                    icon::VIDEO_CAMERA,
                                    "Align view to the game camera",
                                )
                                .clicked()
                            {
                                let cam = input.scene.environment.core_camera();
                                self.cam.look_from(cam.eye, cam.target);
                            }
                        }
                        ViewKind::Game => {
                            ui.label(RichText::new(icon::GAME_CONTROLLER).color(c::TEXT_WEAK));
                            let (mut profile, mut tier) = (self.profile, self.tier);
                            // Both consoles' expanded tiers when the view is
                            // wide enough, else the simulated console's.
                            let every_tier = avail.width() >= TOOLBAR_EVERY_TIER;
                            for (p, name) in [
                                (SimProfile::N64, "N64"),
                                (SimProfile::N3ds, "3DS"),
                                (SimProfile::Native, "PC"),
                                (SimProfile::Web, "Web"),
                            ] {
                                let on = self.profile == p && !self.tier.is_expanded();
                                if theme::toggle_icon(
                                    ui,
                                    on,
                                    name,
                                    &format!("Simulate {name} output"),
                                )
                                .clicked()
                                {
                                    (profile, tier) = (p, HwTier::Base);
                                }
                                // The console's expanded tier (issue #54), after it.
                                if p.has_tiers() && (every_tier || self.profile == p) {
                                    let on = self.profile == p && self.tier.is_expanded();
                                    if tier_toggle(ui, p, on).clicked() {
                                        (profile, tier) = (p, HwTier::Expanded);
                                    }
                                }
                            }
                            if (profile, tier) != (self.profile, self.tier) {
                                self.set_profile_tier(profile, tier, input.project);
                            }
                            if self.profile == SimProfile::Web {
                                let mut canvas = self.web_canvas;
                                egui::ComboBox::from_id_salt("web-canvas")
                                    .selected_text(canvas.label())
                                    .width(96.0)
                                    .show_ui(ui, |ui| {
                                        for c in WebCanvas::ALL {
                                            ui.selectable_value(&mut canvas, c, c.label());
                                        }
                                    })
                                    .response
                                    .on_hover_text(
                                        "The browser canvas: a page of this size, or the panel \
                                         itself (a canvas that fills its page)",
                                    );
                                if canvas != self.web_canvas {
                                    self.web_canvas = canvas;
                                    self.rendered = None;
                                }
                            }
                            if self.profile == SimProfile::N3ds {
                                self.stereo_controls(ui);
                            }
                            if self.profile.is_native() {
                                let mut preset = self.quality;
                                let r = egui::ComboBox::from_id_salt("game-quality")
                                    .selected_text(preset.label())
                                    .width(72.0)
                                    .show_ui(ui, |ui| {
                                        for p in QualityPreset::NAMED {
                                            ui.selectable_value(&mut preset, p, p.label());
                                        }
                                    })
                                    .response
                                    .on_hover_text(
                                        "The quality preset the PC and the Web draw with (the \
                                         Quality tab says what each means)",
                                    );
                                r.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::ComboBox,
                                        true,
                                        "Game view quality",
                                    )
                                });
                                if preset != self.quality {
                                    self.quality = preset;
                                    // The preset's own choice until toggled.
                                    self.dynres = input.quality.is_some_and(|t| {
                                        t.get(preset).dynamic_resolution.is_some()
                                    });
                                }
                                let r = theme::toggle_icon(
                                    ui,
                                    self.dynres,
                                    icon::ARROWS_OUT_SIMPLE,
                                    "Dynamic resolution: the 3D's scale follows the frame time",
                                );
                                let on = self.dynres;
                                r.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::WidgetType::Checkbox,
                                        true,
                                        on,
                                        "Dynamic resolution",
                                    )
                                });
                                if r.clicked() {
                                    self.dynres = !self.dynres;
                                }
                            }
                            ui.separator();
                            if theme::toggle_icon(
                                ui,
                                self.show_budget,
                                icon::GAUGE,
                                "Console budget: tris / sprites / texture vs the profile's Caps",
                            )
                            .clicked()
                            {
                                self.show_budget = !self.show_budget;
                            }
                            // (No room for it in a narrow window: View ›
                            // Surface view in the Game view.)
                            if ui.available_width() >= 3.0 * 33.0 {
                                self.surface_button(ui);
                            }
                            if self.profile == SimProfile::N64 {
                                let mut look = self.renderer.n64_look();
                                if theme::toggle_icon(
                                    ui,
                                    look,
                                    icon::SPARKLE,
                                    "N64 look: 3-point filter + RGBA5551 dither",
                                )
                                .clicked()
                                {
                                    look = !look;
                                    self.renderer.set_n64_look(look);
                                    self.rendered = None;
                                }
                            }
                            if theme::toggle_icon(
                                ui,
                                input.animate,
                                icon::FILM_STRIP,
                                "Preview animations",
                            )
                            .clicked()
                            {
                                actions.push(ViewAction::ToggleAnimate);
                            }
                        }
                    }
                });
            });
    }
}

impl Viewport {
    /// The Game view HUD's stereo line on the 3DS (issue #63): both eyes'
    /// work at the full slider, where the scene has stereo or the preview
    /// is on (then with the default stereo).
    pub fn stereo_hud_line(&self, budgets: &crate::budget::Budgets) -> Option<String> {
        let target = self.target();
        if target.base() != Target::N3ds {
            return None;
        }
        let fb = crate::budget::budget_of(budgets, target);
        let s = fb.stereo.or_else(|| {
            (self.stereo_view != StereoView::Off).then(|| {
                trino_scene::budget::stereo_of(fb, Some(&trino_scene::StereoDef::default().core()))
            })?
        })?;
        Some(format!(
            "stereo ×{}: {} tris · {} GPU passes · {} CPU draws",
            s.eyes, s.tris, s.gpu_vertex_passes, s.cpu_draws
        ))
    }

    /// The Game view's stereo preview on the 3DS (issue #63): the view and,
    /// while one is on, the simulated 3D slider.
    fn stereo_controls(&mut self, ui: &mut egui::Ui) {
        let mut view = self.stereo_view;
        let r = egui::ComboBox::from_id_salt("game-stereo")
            .selected_text(match view {
                StereoView::Off => "3D off",
                v => v.key(),
            })
            .width(78.0)
            .show_ui(ui, |ui| {
                for v in StereoView::ALL {
                    ui.selectable_value(&mut view, v, v.label());
                }
            })
            .response
            .on_hover_text(
                "Stereo preview: the 3DS top screen drawn once per eye, as the console \
                 does with its 3D slider up (the scene's environment.stereo, else the \
                 default separation and convergence)",
            );
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Game view stereo")
        });
        if view != self.stereo_view {
            self.stereo_view = view;
        }
        if self.stereo_view != StereoView::Off {
            let mut k = self.stereo_slider;
            let r = ui
                .add_sized(
                    [56.0, 18.0],
                    theme::view_slider(&mut k, 0.0..=1.0).show_value(false),
                )
                .on_hover_text(format!("The 3D slider: {:.0} %", k * 100.0));
            crate::panels::audio::name_slider(&r, "Game view 3D slider");
            if k != self.stereo_slider {
                self.stereo_slider = k;
            }
        }
    }
}

/// Scene view: the stereo convergence plane (issue #63) — the rectangle
/// the 3DS's top screen covers at the convergence depth in front of the
/// scene's game camera, where points have zero parallax. Shown when the
/// scene has stereo, or the Game view previews it (then at the default
/// convergence).
fn convergence_plane(painter: &egui::Painter, proj: &Proj, input: &ViewInput) {
    let env = &input.scene.environment;
    let conv = match env.core_stereo() {
        Some(s) => s.convergence,
        None if input.stereo_preview => trino_scene::StereoDef::default().convergence,
        None => return,
    };
    let cam = env.core_camera();
    let v = cam.view();
    let row = |i: usize| Vec3::new(v.m[i][0], v.m[i][1], v.m[i][2]);
    let (right, up, fwd) = (row(0), row(1), row(2));
    let half_h = conv * (cam.fov_y * 0.5).tan();
    // The 3DS top screen's 400 × 240.
    let half_w = half_h * (400.0 / 240.0);
    let center = cam.eye + fwd * conv;
    let at = |x: f32, y: f32| center + right * (x * half_w) + up * (y * half_h);
    let color = c::ACCENT.gamma_multiply(0.85);
    let line = |a: Vec3, b: Vec3, width: f32| {
        if let (Some(a), Some(b)) = (proj.project(a), proj.project(b)) {
            painter.line_segment([a, b], Stroke::new(width, color));
        }
    };
    // A faint fill, so the plane reads as a surface.
    let corners: Option<Vec<Pos2>> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .into_iter()
        .map(|(x, y)| proj.project(at(x, y)))
        .collect();
    if let Some(pts) = corners {
        painter.add(egui::Shape::convex_polygon(
            pts,
            c::ACCENT.gamma_multiply(0.12),
            Stroke::NONE,
        ));
    }
    for i in 0..=4 {
        let t = -1.0 + i as f32 * 0.5;
        let w = if i == 0 || i == 4 { 1.4 } else { 0.6 };
        line(at(t, -1.0), at(t, 1.0), w);
        line(at(-1.0, t), at(1.0, t), w);
    }
    if let Some(p) = proj.project(at(-1.0, 1.0)) {
        painter.text(
            p + Vec2::new(4.0, -4.0),
            egui::Align2::LEFT_BOTTOM,
            format!("convergence {conv:.2} m (zero parallax)"),
            egui::FontId::proportional(11.0),
            color,
        );
    }
}

/// Game views at least this wide show both consoles' expanded tiers in the
/// profile picker (narrower: the simulated console's only).
const TOOLBAR_EVERY_TIER: f32 = 560.0;

/// The profile picker's toggle for `profile`'s expanded tier: `+Pak` (the
/// N64 + Expansion Pak) or `New` (the New 3DS), named in full for screen
/// readers and the UI tests.
fn tier_toggle(ui: &mut egui::Ui, profile: SimProfile, on: bool) -> egui::Response {
    let target = target_of(profile).with_tier(HwTier::Expanded);
    let (glyph, why) = match profile {
        SimProfile::N64 => ("+Pak", "8 MB of RAM, the same CPU and RSP"),
        _ => ("New", "804 MHz, 2 cores: twice the crowds and particles"),
    };
    let name = target.long_label();
    let r = theme::toggle_icon(ui, on, glyph, &format!("Simulate {name} output: {why}"));
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name));
    r
}

/// The Scene view's ambient occlusion modes, as radio buttons (toolbar and
/// View menu). Returns true when the mode changed.
pub fn ao_menu(ui: &mut egui::Ui, view: &mut AoView) -> bool {
    let before = *view;
    for v in [AoView::Game, AoView::On, AoView::Off, AoView::Mask] {
        if ui.radio_value(view, v, ao_view_label(v)).clicked() {
            ui.close();
        }
    }
    *view != before
}

/// The Scene view's post-processing modes (issue #64), as radio buttons
/// (View menu). Returns true when the mode changed.
pub fn post_menu(ui: &mut egui::Ui, view: &mut PostView) -> bool {
    let before = *view;
    for v in [PostView::Game, PostView::On, PostView::Off, PostView::Bloom] {
        if ui.radio_value(view, v, post_view_label(v)).clicked() {
            ui.close();
        }
    }
    *view != before
}

pub fn post_view_label(view: PostView) -> &'static str {
    match view {
        PostView::Game => "Post: as the scene sets it",
        PostView::On => "Post: always on (filmic preview)",
        PostView::Off => "Post: off",
        PostView::Bloom => "Post: bloom only (mask)",
    }
}

/// The Scene view's shadow modes, as radio buttons (toolbar and View
/// menu). Returns true when the mode changed.
pub fn shadow_menu(ui: &mut egui::Ui, view: &mut ShadowView) -> bool {
    let before = *view;
    for v in ShadowView::ALL {
        if ui
            .radio_value(view, v, format!("Shadows: {}", v.label().to_lowercase()))
            .clicked()
        {
            ui.close();
        }
    }
    *view != before
}

/// The shadow button's hover: the mode, the tier drawn and what cast.
fn shadow_hover(view: ShadowView, stats: &Stats) -> String {
    let s = &stats.frame.shadows;
    if stats.shadow_tier == trino_core::ShadowTier::None {
        return format!(
            "Shadows: {} (none drawn: the scene has none, or they are off)",
            view.label().to_lowercase()
        );
    }
    format!(
        "Shadows: {} — {} tier: {} blobs, {} planar, {} in the map",
        view.label().to_lowercase(),
        stats.shadow_tier.label(),
        s.blobs,
        s.planar,
        s.mapped
    )
}

pub fn ao_view_label(view: AoView) -> &'static str {
    match view {
        AoView::Game => "As the scene sets it",
        AoView::On => "Always on (preview)",
        AoView::Off => "Off",
        AoView::Mask => "AO only (mask)",
    }
}

/// Nearest entity under `pos`: model boxes (ray vs OBB) and marker dots.
/// The Scene view's fog: as if the orbit eye were never farther than the
/// default orbit distance from its target, so framing a big object (a 30 m
/// river) doesn't back the eye into the fog and paint the view the fog's
/// color. The Game view keeps the scene's fog as is.
pub(crate) fn scene_view_fog(fog: Fog, dist: f32) -> Fog {
    if fog.far <= fog.near {
        return fog;
    }
    let extra = (dist - gizmo::DEFAULT_DIST).max(0.0);
    Fog {
        near: fog.near + extra,
        far: fog.far + extra,
        ..fog
    }
}

/// The boxes of the models of an entity, its items `part`.
fn outline(
    painter: &egui::Painter,
    proj: &Proj,
    input: &ViewInput,
    part: Range<usize>,
    stroke: Stroke,
) {
    for item in &input.resolved.items[part] {
        if let Some((id, _)) = &item.model
            && let Some(m) = input.project.model_by_id(*id)
        {
            for [a, b] in gizmo::box_lines(proj, &item.matrix, m.min, m.max) {
                painter.line_segment([a, b], stroke);
            }
        }
    }
}

/// The budget's line, and what it is of.
type CollisionLine = (
    (crate::kept::Content, Target),
    Option<(String, crate::budget::Level)>,
);

/// What [`colliders`] shows of an item: all it is given, so what is kept of
/// the last frame is never of less.
#[derive(PartialEq)]
struct Body {
    collider: Option<trino_core::physics::Collider>,
    character: Option<trino_core::physics::Character>,
    cell: u8,
    matrix: trino_core::Mat34,
}

impl Body {
    fn of(input: &ViewInput, i: usize) -> Option<Body> {
        input.index.is(i, index::COLLIDER).then(|| {
            let item = &input.resolved.items[i];
            Body {
                collider: item.collider,
                character: item.character,
                cell: item.cell,
                matrix: item.matrix,
            }
        })
    }
}

/// Collider gizmos (issue #66), per shape, in what `trino_core::physics`
/// collides against: solid boxes (and round shapes' boxes, with their
/// rings), one-way boxes with an up arrow, ramps as their wedge, mesh
/// colliders as their triangles, triggers filled, character bodies with
/// their step height.
fn colliders(painter: &egui::Painter, proj: &Proj, input: &ViewInput, items: Range<usize>) {
    use trino_core::physics::{BoundsReason, ColliderPath, Shape, SurfaceKind};
    for item in items.filter_map(|i| Body::of(input, i)) {
        if let Some(ch) = item.character {
            character_gizmo(painter, proj, gizmo::translation(&item.matrix), &ch);
        }
        let Some(col) = item.collider else {
            continue;
        };
        let w = col.world_aabb(&item.matrix);
        // A collider in a cell whose physics is unloaded (issue #115):
        // dimmed, in the gray of what queries leave out.
        if !cell_loaded(input.physics_cells, item.cell) {
            wire_box(painter, proj, &w, Stroke::new(1.0, c::UNLOADED));
            continue;
        }
        // The path the engine takes (ADR 0035 §24): a box turned about Y is
        // drawn turned (it is exact), one that collides as its bounds in
        // the warning colour.
        let path = col.path(&item.matrix);
        let bounds_warn = matches!(
            path,
            ColliderPath::Bounds(
                BoundsReason::Tilted | BoundsReason::Sheared | BoundsReason::RampOffAxis
            )
        );
        let turned = match path {
            ColliderPath::Yawed(y) => Some(turned_matrix(&w, &y)),
            _ => None,
        };
        if col.trigger {
            if let (Some(m), ColliderPath::Yawed(y)) = (&turned, path) {
                let (lo, hi) = turned_local(&w, &y);
                filled_prism(painter, proj, m, lo, hi, c::TRIGGER.gamma_multiply(0.16));
                wire_prism(painter, proj, m, lo, hi, Stroke::new(1.2, c::TRIGGER));
                continue;
            }
            filled_box(painter, proj, &w, c::TRIGGER.gamma_multiply(0.16));
            let tint = if bounds_warn { c::WARN } else { c::TRIGGER };
            wire_box(painter, proj, &w, Stroke::new(1.2, tint));
            continue;
        }
        let faint = Stroke::new(1.0, c::COLLIDER.gamma_multiply(0.45));
        match col.shape {
            Shape::Box { .. } if col.one_way => {
                let s = Stroke::new(1.4, c::ONE_WAY);
                if let (Some(m), ColliderPath::Yawed(y)) = (&turned, path) {
                    let (lo, hi) = turned_local(&w, &y);
                    wire_prism(painter, proj, m, lo, hi, s);
                } else {
                    let s = if bounds_warn {
                        Stroke::new(1.4, c::WARN)
                    } else {
                        s
                    };
                    wire_box(painter, proj, &w, s);
                }
                let top = Vec3::new(w.center().x, w.max.y, w.center().z);
                arrow(painter, proj, top, top + Vec3::new(0.0, 0.6, 0.0), s);
            }
            Shape::Box { .. } => {
                let s = Stroke::new(1.0, c::COLLIDER.gamma_multiply(0.85));
                if let (Some(m), ColliderPath::Yawed(y)) = (&turned, path) {
                    let (lo, hi) = turned_local(&w, &y);
                    wire_prism(painter, proj, m, lo, hi, s);
                } else {
                    let s = if bounds_warn {
                        Stroke::new(1.2, c::WARN)
                    } else {
                        s
                    };
                    wire_box(painter, proj, &w, s);
                }
            }
            Shape::Sphere { .. } | Shape::Capsule { .. } => {
                wire_box(painter, proj, &w, faint);
                let r = w.half().x.max(w.half().z);
                let ctr = w.center();
                let seg = (w.half().y - r).max(0.0);
                let s = Stroke::new(1.2, c::COLLIDER);
                for dy in [-seg, seg] {
                    let p = ctr + Vec3::new(0.0, dy, 0.0);
                    ring(
                        painter,
                        proj,
                        p,
                        Vec3::new(1.0, 0.0, 0.0),
                        Vec3::new(0.0, 0.0, 1.0),
                        r,
                        s,
                    );
                }
                ring(
                    painter,
                    proj,
                    ctr,
                    Vec3::new(1.0, 0.0, 0.0),
                    Vec3::new(0.0, 1.0, 0.0),
                    r,
                    s,
                );
                ring(
                    painter,
                    proj,
                    ctr,
                    Vec3::new(0.0, 0.0, 1.0),
                    Vec3::new(0.0, 1.0, 0.0),
                    r,
                    s,
                );
            }
            Shape::Ramp { .. } => {
                if let Some(solid) = col.world_solid(&item.matrix)
                    && let SurfaceKind::Ramp(dir) = solid.kind
                {
                    wedge(painter, proj, &solid.aabb, dir, Stroke::new(1.4, c::RAMP));
                    // Off the axes or tilted it is its bounds: show them.
                    if bounds_warn {
                        wire_box(painter, proj, &w, Stroke::new(1.0, c::WARN));
                    }
                }
            }
            Shape::Mesh { mesh, .. } => match input.project.collision_mesh(mesh) {
                Some(m) => {
                    let inst = trino_core::physics::MeshInstance::new(m, item.matrix);
                    let s = Stroke::new(1.0, c::MESH_COLLIDER.gamma_multiply(0.9));
                    for t in 0..m.triangle_count().min(4000) {
                        let [a, b, d] = inst.triangle(t);
                        line(painter, proj, a, b, s);
                        line(painter, proj, b, d, s);
                        line(painter, proj, d, a, s);
                    }
                }
                None => wire_box(painter, proj, &w, Stroke::new(1.0, c::WARN)),
            },
        }
    }
}

/// A character body: its box from the feet, the step height it climbs.
fn character_gizmo(
    painter: &egui::Painter,
    proj: &Proj,
    feet: Vec3,
    ch: &trino_core::physics::Character,
) {
    let half = Vec3::new(ch.radius, ch.height * 0.5, ch.radius);
    let body = trino_core::Aabb::from_center_half(feet + Vec3::new(0.0, half.y, 0.0), half);
    wire_box(painter, proj, &body, Stroke::new(1.4, c::CHARACTER));
    if ch.step_height > 0.0 {
        let step = trino_core::Aabb::new(
            Vec3::new(body.min.x, feet.y, body.min.z),
            Vec3::new(body.max.x, feet.y + ch.step_height, body.max.z),
        );
        filled_box(painter, proj, &step, c::CHARACTER.gamma_multiply(0.18));
    }
    arrow(
        painter,
        proj,
        feet,
        feet + Vec3::new(0.0, ch.height + 0.3, 0.0),
        Stroke::new(1.0, c::CHARACTER.gamma_multiply(0.7)),
    );
}

/// The controller's debug overlay while Play here walks the hero (issue
/// #66): its body, the ground normal at its feet, the step probe ahead,
/// and a status line.
fn controller_overlay(
    painter: &egui::Painter,
    proj: &Proj,
    ctl: &trino_core::physics::CharacterController<f32>,
    rep: &trino_core::physics::StepReport<f32>,
) {
    let pos: Vec3 = ctl.pos.into();
    let half: Vec3 = ctl.cfg.half.into();
    let body = trino_core::Aabb::from_center_half(pos, half);
    let color = if rep.sliding {
        c::WARN
    } else if ctl.on_ground {
        c::CHARACTER
    } else {
        c::TEXT_WEAK
    };
    wire_box(painter, proj, &body, Stroke::new(1.6, color));
    let feet = pos - Vec3::new(0.0, half.y, 0.0);
    if ctl.on_ground || rep.sliding {
        let n: Vec3 = ctl.ground_normal.into();
        arrow(
            painter,
            proj,
            feet,
            feet + n * 1.2,
            Stroke::new(2.0, c::AXIS_Y),
        );
    }
    let v: Vec3 = ctl.vel.into();
    let flat = Vec3::new(v.x, 0.0, v.z);
    let speed = trino_core::math3d::sqrt(flat.dot(flat));
    if ctl.cfg.step_height > 0.0 && speed > 0.1 {
        let ahead = flat * (half.x * 2.0 / speed);
        let probe = trino_core::Aabb::new(
            Vec3::new(body.min.x, feet.y, body.min.z) + ahead,
            Vec3::new(body.max.x, feet.y + ctl.cfg.step_height, body.max.z) + ahead,
        );
        let s = if rep.stepped { c::OK } else { c::TRIGGER };
        wire_box(painter, proj, &probe, Stroke::new(1.2, s));
    }
    let status = format!(
        "{}  {}{}{}  ground {}  normal ({:.2}, {:.2}, {:.2})  vel ({:.1}, {:.1}, {:.1})",
        icon::PERSON_SIMPLE_WALK,
        if ctl.on_ground {
            "grounded"
        } else {
            "airborne"
        },
        if rep.sliding { " · sliding" } else { "" },
        if rep.stepped { " · stepped" } else { "" },
        match (rep.standing_on, rep.mesh_ground) {
            (Some(i), _) => format!("solid #{i}"),
            (None, Some((m, t))) => format!("mesh {m} tri {t}"),
            _ => "none".into(),
        },
        ctl.ground_normal.x,
        ctl.ground_normal.y,
        ctl.ground_normal.z,
        v.x,
        v.y,
        v.z,
    );
    let at = proj.rect.left_bottom() + Vec2::new(8.0, -22.0);
    painter.rect_filled(
        Rect::from_min_size(
            at - Vec2::new(4.0, 2.0),
            Vec2::new(proj.rect.width().min(560.0), 20.0),
        ),
        CornerRadius::same(4),
        Color32::from_black_alpha(170),
    );
    painter.text(
        at,
        egui::Align2::LEFT_TOP,
        status,
        egui::FontId::proportional(12.0),
        c::TEXT,
    );
}

/// What the Shape tool's button says; the keys are not to be guessed.
const SHAPE_TIP: &str = "Shape tool (T): colliders, lights, props, the sun\n\
    On a path: Shift + click or drag its line to add a point,\n\
    Ctrl + click a point (or Delete over it) to delete it";

/// Did Delete go down in `e`, or (`again`) come once more as it is held?
fn delete(e: &egui::Event, again: bool) -> bool {
    matches!(
        e,
        egui::Event::Key {
            key: egui::Key::Delete,
            pressed: true,
            repeat,
            ..
        } if *repeat == again
    )
}

/// Delete is nobody's for the rest of this frame.
fn no_delete(ui: &egui::Ui) {
    ui.input_mut(|i| i.events.retain(|e| !delete(e, false) && !delete(e, true)));
}

pub fn line(painter: &egui::Painter, proj: &Proj, a: Vec3, b: Vec3, s: Stroke) {
    if let (Some(p), Some(q)) = (proj.project(a), proj.project(b)) {
        painter.line_segment([p, q], s);
    }
}

fn arrow(painter: &egui::Painter, proj: &Proj, a: Vec3, b: Vec3, s: Stroke) {
    if let (Some(p), Some(q)) = (proj.project(a), proj.project(b)) {
        painter.arrow(p, q - p, s);
    }
}

fn wire_box(painter: &egui::Painter, proj: &Proj, b: &trino_core::Aabb, s: Stroke) {
    for [p, q] in gizmo::box_lines(
        proj,
        &trino_core::Mat34::IDENTITY,
        [b.min.x, b.min.y, b.min.z],
        [b.max.x, b.max.y, b.max.z],
    ) {
        painter.line_segment([p, q], s);
    }
}

/// A box's six faces, translucent (trigger volumes).
fn filled_box(painter: &egui::Painter, proj: &Proj, b: &trino_core::Aabb, fill: Color32) {
    let id = trino_core::Mat34::IDENTITY;
    filled_prism(painter, proj, &id, b.min, b.max, fill);
}

/// The box from `lo` to `hi` (local) under `world`: a turned box's prism.
fn wire_prism(
    painter: &egui::Painter,
    proj: &Proj,
    world: &trino_core::Mat34,
    lo: Vec3,
    hi: Vec3,
    s: Stroke,
) {
    for [p, q] in gizmo::box_lines(proj, world, [lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]) {
        painter.line_segment([p, q], s);
    }
}

/// [`wire_prism`]'s six faces, translucent.
fn filled_prism(
    painter: &egui::Painter,
    proj: &Proj,
    world: &trino_core::Mat34,
    lo: Vec3,
    hi: Vec3,
    fill: Color32,
) {
    let p = |x: bool, y: bool, z: bool| {
        world.transform_point(Vec3::new(
            if x { hi.x } else { lo.x },
            if y { hi.y } else { lo.y },
            if z { hi.z } else { lo.z },
        ))
    };
    let faces = [
        [
            p(false, false, false),
            p(true, false, false),
            p(true, true, false),
            p(false, true, false),
        ],
        [
            p(false, false, true),
            p(true, false, true),
            p(true, true, true),
            p(false, true, true),
        ],
        [
            p(false, false, false),
            p(false, true, false),
            p(false, true, true),
            p(false, false, true),
        ],
        [
            p(true, false, false),
            p(true, true, false),
            p(true, true, true),
            p(true, false, true),
        ],
        [
            p(false, true, false),
            p(true, true, false),
            p(true, true, true),
            p(false, true, true),
        ],
        [
            p(false, false, false),
            p(true, false, false),
            p(true, false, true),
            p(false, false, true),
        ],
    ];
    for f in faces {
        let pts: Option<Vec<Pos2>> = f.iter().map(|&v| proj.project(v)).collect();
        if let Some(pts) = pts {
            painter.add(egui::Shape::convex_polygon(pts, fill, Stroke::NONE));
        }
    }
}

/// What the Inspector says about the path a collider takes (ADR 0035 §24),
/// and whether it is a warning.
///
/// `matrix` is the collider's world matrix: a box repeats every 90°, so the
/// engine stores a turn folded to ±45° (60° as -30°) and the label shows the
/// angle as authored, and the stored one when they differ.
pub(crate) fn path_label(
    path: trino_core::physics::ColliderPath,
    matrix: &trino_core::Mat34,
) -> (String, bool) {
    use trino_core::physics::{BoundsReason, ColliderPath};
    match path {
        ColliderPath::Box => ("Path: aligned box, exact".into(), false),
        ColliderPath::OneWay => ("Path: aligned one-way box, exact".into(), false),
        ColliderPath::Trigger => ("Path: aligned trigger box, exact".into(), false),
        ColliderPath::Wedge => ("Path: ramp on a world axis, exact".into(), false),
        ColliderPath::Mesh => ("Path: triangle mesh".into(), false),
        ColliderPath::Yawed(y) => {
            let (ax, az) = y.axis();
            let stored = (-az).atan2(ax).to_degrees();
            let authored = (-matrix.m[2][0]).atan2(matrix.m[0][0]).to_degrees();
            let d = (authored - stored).rem_euclid(360.0);
            let angle = if !(0.05..=359.95).contains(&d) {
                format!("{authored:.1}°")
            } else {
                format!(
                    "{authored:.1}° (stored as {stored:.1}°: the same box, a box repeats \
                     every 90°)"
                )
            };
            (
                format!(
                    "Path: box turned {angle} about Y, exact in rays, casts, overlaps and \
                     triggers (the character controller meets its bounds)"
                ),
                false,
            )
        }
        ColliderPath::Bounds(BoundsReason::Round) => (
            "Path: round shape, collides as its bounding box".into(),
            false,
        ),
        ColliderPath::Bounds(why) => (
            format!(
                "Path: collides as its bounding box ({}): {}",
                match why {
                    BoundsReason::Tilted => "tilted",
                    BoundsReason::Sheared => "sheared",
                    _ => "ramp off the world axes",
                },
                "use a Ramp or a Mesh collider"
            ),
            true,
        ),
    }
}

/// The world matrix of a turned box's frame: its centre (the bounds'
/// centre) and its local X and Z axes ([`trino_core::physics::Yaw`]).
pub(crate) fn turned_matrix(
    bounds: &trino_core::Aabb,
    y: &trino_core::physics::Yaw,
) -> trino_core::Mat34 {
    let (ax, az) = y.axis();
    let c = bounds.center();
    trino_core::Mat34 {
        m: [
            [ax, 0.0, -az, c.x],
            [0.0, 1.0, 0.0, c.y],
            [az, 0.0, ax, c.z],
        ],
    }
}

/// The corners of a turned box in its own frame: its halves along the turn
/// and the bounds' vertical half.
pub(crate) fn turned_local(
    bounds: &trino_core::Aabb,
    y: &trino_core::physics::Yaw,
) -> (Vec3, Vec3) {
    let (hx, hz) = y.half();
    let hy = bounds.half().y;
    (Vec3::new(-hx, -hy, -hz), Vec3::new(hx, hy, hz))
}

fn ring(painter: &egui::Painter, proj: &Proj, c0: Vec3, u: Vec3, v: Vec3, r: f32, s: Stroke) {
    const N: usize = 24;
    let at = |i: usize| {
        let a = i as f32 / N as f32 * core::f32::consts::TAU;
        c0 + u * (a.cos() * r) + v * (a.sin() * r)
    };
    for i in 0..N {
        line(painter, proj, at(i), at(i + 1), s);
    }
}

/// A ramp's wedge: the bottom, the high side and the slope.
fn wedge(
    painter: &egui::Painter,
    proj: &Proj,
    b: &trino_core::Aabb,
    dir: trino_core::physics::RampDir,
    s: Stroke,
) {
    use trino_core::physics::RampDir;
    let (lo, hi) = (b.min, b.max);
    // Bottom corners, then the high edge's two top corners.
    let bottom = [
        Vec3::new(lo.x, lo.y, lo.z),
        Vec3::new(hi.x, lo.y, lo.z),
        Vec3::new(hi.x, lo.y, hi.z),
        Vec3::new(lo.x, lo.y, hi.z),
    ];
    let (t0, t1) = match dir {
        RampDir::PosX => (Vec3::new(hi.x, hi.y, lo.z), Vec3::new(hi.x, hi.y, hi.z)),
        RampDir::NegX => (Vec3::new(lo.x, hi.y, lo.z), Vec3::new(lo.x, hi.y, hi.z)),
        RampDir::PosZ => (Vec3::new(lo.x, hi.y, hi.z), Vec3::new(hi.x, hi.y, hi.z)),
        RampDir::NegZ => (Vec3::new(lo.x, hi.y, lo.z), Vec3::new(hi.x, hi.y, lo.z)),
    };
    for i in 0..4 {
        line(painter, proj, bottom[i], bottom[(i + 1) % 4], s);
    }
    line(painter, proj, t0, t1, s);
    for t in [t0, t1] {
        // Down to the bottom corner under it, and across to the low edge.
        let under = Vec3::new(t.x, lo.y, t.z);
        line(painter, proj, t, under, s);
        let low = match dir {
            RampDir::PosX => Vec3::new(lo.x, lo.y, t.z),
            RampDir::NegX => Vec3::new(hi.x, lo.y, t.z),
            RampDir::PosZ => Vec3::new(t.x, lo.y, lo.z),
            RampDir::NegZ => Vec3::new(t.x, lo.y, hi.z),
        };
        line(painter, proj, t, low, s);
    }
}

/// The Scene view's shadow debug: each receiver's rectangle (where blob
/// and planar shadows land) and each caster's bounds, in the debug color
/// its shadows draw in.
fn shadow_debug(painter: &egui::Painter, proj: &Proj, input: &ViewInput) {
    let d = ShadowView::DEBUG_COLOR;
    let color = Color32::from_rgb(d.r, d.g, d.b);
    let stroke = Stroke::new(1.4, color);
    for plane in input.resolved.receivers() {
        // An endless ground shows its middle 40 m.
        let h = |v: f32| v.min(20.0);
        let (hx, hy) = (h(plane.half.x), h(plane.half.y));
        let corners = [(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)]
            .map(|(x, y)| proj.project(plane.at(TVec2::new(x, y))));
        for i in 0..4 {
            if let (Some(a), Some(b)) = (corners[i], corners[(i + 1) % 4]) {
                painter.line_segment([a, b], stroke);
            }
        }
    }
    let stroke = Stroke::new(1.0, color.gamma_multiply(0.6));
    for item in &input.resolved.items {
        if !item.params.shadow.casts() {
            continue;
        }
        if let Some((id, _)) = &item.model
            && let Some(m) = input.project.model_by_id(*id)
        {
            for [a, b] in gizmo::box_lines(proj, &item.matrix, m.min, m.max) {
                painter.line_segment([a, b], stroke);
            }
        }
    }
}

/// Is `cell`'s physics loaded in `mask`? What is in no cell always is.
pub fn cell_loaded(mask: u64, cell: u8) -> bool {
    cell == trino_core::vis::NO_CELL || (cell < 64 && mask & (1u64 << cell) != 0)
}

/// Each cell's physics, as `physics check` counts it: (solids, triggers,
/// mesh colliders) per cell id (issue #115).
pub fn cell_physics(
    resolved: &trino_scene::Resolved,
) -> std::collections::BTreeMap<u8, [usize; 3]> {
    let mut m = std::collections::BTreeMap::new();
    for item in resolved.items.iter().filter(|i| i.exported()) {
        let Some(c) = item.collider else { continue };
        let e: &mut [usize; 3] = m.entry(item.cell).or_default();
        if c.trigger {
            e[1] += 1;
        } else if matches!(c.shape, trino_core::physics::Shape::Mesh { .. }) {
            e[2] += 1;
        } else {
            e[0] += 1;
        }
    }
    m
}

/// Cell and portal wireframes: the world boxes `trino_core::vis` uses. A
/// cell is labelled with its physics (issue #115) and grayed when that is
/// unloaded.
fn vis_volumes(painter: &egui::Painter, proj: &Proj, input: &ViewInput) {
    if !input.index.has(index::VOLUME) {
        return;
    }
    let physics = input.index.cell_physics();
    for item in &input.resolved.items {
        let Some(volume) = item.vis else {
            continue;
        };
        let (half, is_cell) = (volume.half(), volume.is_cell());
        let color = if is_cell { c::CELL } else { c::PORTAL };
        let loaded = !is_cell || cell_loaded(input.physics_cells, item.cell);
        let p = gizmo::translation(&item.matrix);
        let color = if loaded { color } else { c::UNLOADED };
        let stroke = Stroke::new(1.0, color.gamma_multiply(0.7));
        // The box `trino_core::vis` tests: along the node's axes when it is
        // turned about Y, else the world's.
        let [x, z] = if volume.flags().has(trino_core::VisFlags::TURNED) {
            trino_core::vis::turn_of(&item.matrix)
        } else {
            trino_core::vis::NO_TURN
        };
        let frame = trino_core::Mat34 {
            m: [[x, 0.0, -z, p.x], [0.0, 1.0, 0.0, p.y], [z, 0.0, x, p.z]],
        };
        for [a, b] in gizmo::box_lines(
            proj,
            &frame,
            [-half.x, -half.y, -half.z],
            [half.x, half.y, half.z],
        ) {
            painter.line_segment([a, b], stroke);
        }
        if is_cell
            && let Some([solids, triggers, meshes]) = physics.get(&item.cell)
            && let Some(at) = proj.project(p + Vec3::new(0.0, half.y, 0.0))
        {
            let mut text = format!("cell {} · {solids} solid(s)", item.cell);
            if *triggers > 0 {
                text.push_str(&format!(" · {triggers} trigger(s)"));
            }
            if *meshes > 0 {
                text.push_str(&format!(" · {meshes} mesh(es)"));
            }
            if !loaded {
                text.push_str(" · unloaded");
            }
            painter.text(
                at,
                egui::Align2::CENTER_BOTTOM,
                text,
                egui::FontId::proportional(11.0),
                color,
            );
        }
    }
}

/// The reach of a light in the world, as line segments: three great circles
/// for a point light; for a spot its cone, cut where the light ends, and the
/// ring where it stops being at full strength.
pub fn light_lines(light: &trino_core::LocalLight) -> Vec<[Vec3; 2]> {
    let mut out = Vec::new();
    let mut circle = |at, u, v, r| out.extend(volume::circle(at, u, v, r));
    let (x, y, z) = (
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
    );
    let (at, r) = (light.pos, light.radius);
    match light.kind {
        trino_core::LightKind::Point => {
            circle(at, x, y, r);
            circle(at, y, z, r);
            circle(at, z, x, r);
        }
        trino_core::LightKind::Spot { dir, inner, outer } => {
            let (u, v) = across(dir);
            for half in [outer, inner] {
                circle(at + dir * (r * half.cos()), u, v, r * half.sin());
            }
            let (s, c) = outer.sin_cos();
            for e in [u, v, u * -1.0, v * -1.0] {
                out.push([at, at + dir * (r * c) + e * (r * s)]);
            }
        }
    }
    out
}

/// What the selected cameras see, but for the one looked through.
fn cameras(painter: &egui::Painter, proj: &Proj, input: &ViewInput, through: Option<usize>) {
    for i in input.index.picked(index::CAMERA) {
        let item = &input.resolved.items[i];
        let Some(view) = item.camera.filter(|_| through != Some(i)) else {
            continue;
        };
        let stroke = Stroke::new(1.2, c::CAMERA.gamma_multiply(0.8));
        for [a, b] in carried::camera_lines(&view, &item.matrix) {
            line(painter, proj, a, b, stroke);
        }
    }
}

/// The selected entities' lights: their reach and cone.
fn lights(painter: &egui::Painter, proj: &Proj, input: &ViewInput) {
    for i in input.index.picked(index::LIGHT) {
        let item = &input.resolved.items[i];
        let Some(l) = item.light else { continue };
        let stroke = Stroke::new(1.2, c::LIGHT.gamma_multiply(0.8));
        for [a, b] in light_lines(&l.at(&item.matrix)) {
            line(painter, proj, a, b, stroke);
        }
    }
}

/// The selected entities' props that have a gizmo, each named.
fn props(painter: &egui::Painter, proj: &Proj, input: &ViewInput) {
    let Some(schema) = input.props_schema else {
        return;
    };
    for i in input.index.picked(index::PROPS) {
        let item = &input.resolved.items[i];
        let blocks = item
            .blocks()
            .filter_map(|p| Some((p, schema.kind(&p.kind)?)));
        // (A gizmo's other keys are of its own block.)
        for (p, kind, f) in blocks.flat_map(|(p, k)| p.fields.iter().map(move |f| (p, k, f))) {
            let Some(g) = kind.field(&f.key).and_then(|s| s.gizmo.as_ref()) else {
                continue;
            };
            let drawn = prop_gizmo::drawn(g, &f.value, &p.fields, &item.matrix);
            let color = prop_gizmo::color(g);
            let stroke = Stroke::new(1.4, color.gamma_multiply(0.85));
            for [a, b] in &drawn.lines {
                line(painter, proj, *a, *b, stroke);
            }
            for [a, b] in &drawn.arrows {
                arrow(painter, proj, *a, *b, stroke);
            }
            let last = drawn.lines.last().or(drawn.arrows.last());
            if let Some(at) = last.and_then(|l| proj.project(l[1])) {
                painter.text(
                    at + Vec2::new(4.0, -4.0),
                    egui::Align2::LEFT_BOTTOM,
                    prop_gizmo::label(g, &f.key),
                    egui::FontId::proportional(11.0),
                    color,
                );
            }
        }
    }
}

/// What a pin says of its entity.
const PINS: [&str; 4] = [
    icon::MAP_PIN,
    icon::LIGHTBULB,
    icon::VIDEO_CAMERA,
    icon::SPARKLE,
];

/// Which of [`PINS`] item `i` has.
fn pin_of(input: &ViewInput, i: usize) -> usize {
    let kinds = [index::LIGHT, index::CAMERA, index::EFFECT];
    let of = kinds.iter().position(|k| input.index.is(i, *k));
    of.map_or(0, |k| k + 1)
}

/// The pins of the true empties ([`index::PIN`]).
fn markers(
    painter: &egui::Painter,
    proj: &Proj,
    input: &ViewInput,
    items: Range<usize>,
    hover: Option<&[usize]>,
) {
    let pins = PINS.map(|i| crate::overlay::glyph(painter, i, 11.0));
    // What a pin at a point covers.
    let seen = painter.clip_rect().expand(12.0);
    for i in items.filter(|i| input.index.is(*i, index::PIN)) {
        let Some(p) = proj.project(input.index.origin(i)) else {
            continue;
        };
        let item = &input.resolved.items[i];
        let selected = input.selected == Some(item.owner.as_slice());
        let hovered = hover == Some(item.owner.as_slice());
        // (A name goes further than its pin.)
        if !(selected || hovered || seen.contains(p)) {
            continue;
        }
        let col = if selected { c::ACCENT } else { c::TEXT_WEAK };
        painter.circle(p, 9.0, c::BG0.gamma_multiply(0.8), Stroke::new(1.5, col));
        let pin = &pins[pin_of(input, i)];
        let at = egui::Align2::CENTER_CENTER.anchor_size(p, pin.size());
        painter.galley(at.min, pin.clone(), col);
        if selected || hovered {
            pin_name(painter, p, item);
        }
    }
}

/// The name beside the pin of what is selected or under the pointer.
fn pin_name(painter: &egui::Painter, p: Pos2, item: &DrawItem) {
    painter.text(
        p + Vec2::new(13.0, 0.0),
        egui::Align2::LEFT_CENTER,
        item.name.rsplit('/').next().unwrap_or(&item.name),
        egui::FontId::proportional(12.0),
        Color32::from_white_alpha(200),
    );
}

/// The selected camera's picture, in a corner of the view. True to look
/// through the camera.
fn picture_card(
    ui: &mut egui::Ui,
    place: Rect,
    item: &DrawItem,
    texture: Option<egui::TextureId>,
) -> bool {
    let over = ui.interact(place, ui.id().with("camera-picture"), Sense::click());
    let painter = ui.painter_at(place.expand(2.0));
    painter.rect_filled(place, CornerRadius::ZERO, c::BG0);
    if let Some(texture) = texture {
        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        painter.image(texture, place, whole, Color32::WHITE);
    }
    let stroke = Stroke::new(1.0, c::CAMERA.gamma_multiply(0.8));
    painter.rect_stroke(place, CornerRadius::ZERO, stroke, egui::StrokeKind::Outside);
    let bar = Rect::from_min_size(place.min, Vec2::new(place.width(), 24.0));
    painter.rect_filled(bar, CornerRadius::ZERO, c::BG0.gamma_multiply(0.7));
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bar.shrink2(Vec2::new(6.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let look = theme::named_icon_button(&mut bar, icon::EYE, "Look through this camera");
    let name = item.name.rsplit('/').next().unwrap_or(&item.name);
    let name = RichText::new(format!("{}  {name}", icon::VIDEO_CAMERA)).size(12.0);
    bar.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add(egui::Label::new(name).truncate().selectable(false));
    });
    over.double_clicked() || look.clicked()
}

/// Says whose camera the view looks through. True to look no longer.
fn through_banner(ui: &mut egui::Ui, view: Rect, name: &str) -> bool {
    // (Beside the orientation widget: in a narrow view, short of it.)
    let right = view.max.x - 48.0 - gizmo::AXIS_WIDGET_RADIUS - 8.0;
    let size = Vec2::new((right - view.min.x - 10.0).clamp(80.0, 300.0), 28.0);
    let x = view.center().x.min(right - 0.5 * size.x);
    let place = Rect::from_center_size(Pos2::new(x, view.min.y + 62.0), size);
    let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(place));
    let frame = egui::Frame::new()
        .fill(c::BG1.gamma_multiply(0.9))
        .stroke(Stroke::new(1.0, c::CAMERA.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(8, 3));
    frame
        .show(&mut bar, |ui| {
            let line = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(line, |ui| {
                let left = theme::icon_button(ui, icon::X, "Back to the view's own camera");
                let text = format!("{}  Looking through {name}", icon::VIDEO_CAMERA);
                let line = egui::Layout::left_to_right(egui::Align::Center);
                ui.with_layout(line, |ui| {
                    ui.add(egui::Label::new(text).truncate().selectable(false))
                        .on_hover_text("Moving the view leaves it too, from the same place");
                });
                left.clicked()
            })
            .inner
        })
        .inner
}

/// All that the item under the pointer is found by.
#[derive(PartialEq)]
struct HoverKey {
    at: Pos2,
    rect: Rect,
    camera: trino_core::Camera3,
    look: Look,
    profile: SimProfile,
    /// The console's tier, which picks the models drawn.
    target: trino_scene::Target,
    content: (crate::kept::Content, usize),
    /// With the pins off, those of the selection show.
    chosen: Option<u64>,
    animate: bool,
    /// The frame drawn, while something posed plays.
    frame: Option<u64>,
    lod: Option<(Vec<usize>, f32)>,
}

/// Bounding sphere of an entity subtree (focus / frame selection).
pub fn selection_sphere(input: &ViewInput, path: &[usize]) -> Option<(Vec3, f32)> {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    let mut any = false;
    for item in &input.resolved.items[input.resolved.under(path)] {
        let mut add = |p: Vec3| {
            any = true;
            for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
                lo[k] = lo[k].min(v);
                hi[k] = hi[k].max(v);
            }
        };
        match item
            .model
            .as_ref()
            .and_then(|(id, _)| input.project.model_by_id(*id))
        {
            Some(m) => {
                for i in 0..8 {
                    let corner = Vec3::new(
                        if i & 1 == 0 { m.min[0] } else { m.max[0] },
                        if i & 2 == 0 { m.min[1] } else { m.max[1] },
                        if i & 4 == 0 { m.min[2] } else { m.max[2] },
                    );
                    add(item.matrix.transform_point(corner));
                }
            }
            None => add(gizmo::translation(&item.matrix)),
        }
    }
    any.then(|| {
        let c = Vec3::new(
            (lo[0] + hi[0]) * 0.5,
            (lo[1] + hi[1]) * 0.5,
            (lo[2] + hi[2]) * 0.5,
        );
        let d = Vec3::new(hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]);
        (c, (d.dot(d).sqrt() * 0.5).max(0.5))
    })
}

/// Ground grid: 1 m lines, brighter every 5 m, colored X (red) / Z (blue)
/// axes. Thin quads, so it is z-buffered against the scene like Unity's.
pub(crate) fn grid_tmdl() -> Vec<u8> {
    let mut d = MeshData::default();
    let mut quad = |a: [f32; 3], b: [f32; 3], w: f32, col: [u8; 4], along_x: bool| {
        let base = d.positions.len() as u32;
        let (ox, oz) = if along_x { (0.0, w) } else { (w, 0.0) };
        // A hair above y = 0 so it sits on ground planes without z-fighting.
        let y = 0.006;
        for p in [
            [a[0] - ox, y, a[2] - oz],
            [b[0] - ox, y, b[2] - oz],
            [b[0] + ox, y, b[2] + oz],
            [a[0] + ox, y, a[2] + oz],
        ] {
            d.positions.push(p);
            d.normals.push([0.0, 1.0, 0.0]);
            d.colors.push(col);
        }
        d.indices
            .extend([base, base + 2, base + 1, base, base + 3, base + 2]);
    };
    let e = GRID_EXTENT as f32;
    for i in -GRID_EXTENT..=GRID_EXTENT {
        let v = i as f32;
        let major = i % 5 == 0;
        let (w, col) = if major {
            (0.014, [92, 98, 120, 255])
        } else {
            (0.008, [58, 62, 78, 255])
        };
        // The z = 0 line runs along X (red axis); x = 0 runs along Z (blue).
        let (along_x, along_z) = if i == 0 {
            ((0.02, [240, 86, 107, 255]), (0.02, [80, 142, 255, 255]))
        } else {
            ((w, col), (w, col))
        };
        quad([-e, 0.0, v], [e, 0.0, v], along_x.0, along_x.1, true);
        quad([v, 0.0, -e], [v, 0.0, e], along_z.0, along_z.1, false);
    }
    d.encode().expect("grid mesh")
}

#[cfg(test)]
mod web_canvas_tests {
    use super::WebCanvas;

    /// The Game view renders what a browser would for its canvas: the
    /// output over the auto pixel scale (`sim::native_internal`).
    #[test]
    fn presets_render_the_browsers_picture() {
        assert_eq!(WebCanvas::Hd1080.picture((10, 10)), (640, 360));
        assert_eq!(WebCanvas::Hd720.picture((10, 10)), (640, 360));
        // Responsive: the panel itself (a 1200×800 panel at 2 lines per px).
        assert_eq!(WebCanvas::Responsive.picture((1200, 800)), (600, 400));
        assert_eq!(WebCanvas::parse("720"), Some(WebCanvas::Hd720));
        assert_eq!(WebCanvas::parse("1080p"), Some(WebCanvas::Hd1080));
        assert_eq!(WebCanvas::parse("responsive"), Some(WebCanvas::Responsive));
        assert_eq!(WebCanvas::parse("4k"), None);
    }
}
