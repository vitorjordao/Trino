//! The editor application: state, the command queue panels talk through,
//! menus / toolbar / status bar, file sync (hot reload of scenes, prefabs,
//! materials and assets), shortcuts and undo.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::Receiver;
use std::time::Instant;

use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke, Vec2};
use trino_asset_pipeline as pipeline;
use trino_core::Vec3;
use trino_platform_pc::SimProfile;
use trino_scene::clip::{Clip, Refs, top_level};
use trino_scene::follow::Reshape;
use trino_scene::{
    Change, Entity, Library, MaterialDef, ModelComponent, Prefab, PrefabInstance, Replaced,
    Resolved, Scene, SpriteComponent, resolve,
};

use crate::census::Census;
use crate::changes::Noted;
use crate::dialogs::{Dialog, Named};
use crate::doc::{Doc, DocKind, Saving};
use crate::index::{self, Index};
use crate::kept::{Kept, Work};
use crate::level_editor::LevelEditor;
use crate::level_files::{Outside, Written};
use crate::log::{Level, Log};
use crate::pictures::{PER_FRAME, Picture, Wanted};
use crate::play_game::{GameLink, PlayChoice, PlayMode};
use crate::project::{Project, Thumbnailer};
use crate::theme::{self, c, icon};
use crate::viewport::{AssetPayload, ViewAction, ViewChoice, ViewInput, ViewKind, Viewport};

pub const LEVEL_PATH: &str = "examples/platformer/src/level1.txt";

/// What a new variant is of.
#[derive(Clone, Debug, PartialEq)]
pub enum VariantOf {
    /// Of the prefab, with what the instance at this path changes in it; the
    /// instance is the variant's then.
    Instance(Vec<usize>),
    /// Of this prefab, with nothing changed yet.
    Prefab(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Scene,
    Game,
    Level,
    Animation,
    Hierarchy,
    Inspector,
    Assets,
    /// The project mix (`assets/audio.toml`, issue #53).
    Mixer,
    /// The quality presets (`assets/quality.ron`, issue #55).
    Quality,
    /// What the assets take of each console's RAM, by group (issue #56).
    Memory,
    Console,
    /// What is wrong with the scene, one row each (issue #335).
    Problems,
    /// The UI screens (`ui/*.ui.ron`, issue #58).
    Ui,
    /// Accessibility (issue #60): semantic palettes, the views' color-vision
    /// simulation, the checklist.
    Accessibility,
    /// The string tables (`assets/i18n/*.ron`, issue #59).
    Localization,
    /// Shipping (issue #61): achievements (`assets/achievements.ron`) and
    /// packaging (`trino.toml`).
    Project,
    /// Timeline traces (`target/traces/*.json|*.log`, issue #62): zones per
    /// track, a frame's flame graph, per-zone statistics and an A/B diff.
    Profiler,
    /// Local players and network play (issue #67): `[players]` / `[net]`,
    /// a simulated network, two local instances online, the lobby.
    Net,
    /// The project's PC saves decoded read-only (issue #68): slots,
    /// sequence numbers, checks, the version tag.
    Saves,
    /// Illustrated story scenes (issue #380).
    Story,
    /// The parts of a modular kit (`kits/*.kit.ron`, issue #370), picked and
    /// snapped into the scene.
    Kit,
}

impl Tab {
    /// Whether the project has anything for this tab: the Level tab paints
    /// the engine's own 2D platformer level, a file no other project has
    /// (there it only showed "No such file").
    pub fn offered(self) -> bool {
        (self != Tab::Level || Path::new(LEVEL_PATH).is_file())
            && (self != Tab::Kit || Path::new(trino_scene::kit::KITS_DIR).is_dir())
    }

    /// Every tab, in the Window menu's order.
    pub const ALL: [Tab; 21] = [
        Tab::Scene,
        Tab::Game,
        Tab::Hierarchy,
        Tab::Inspector,
        Tab::Assets,
        Tab::Console,
        Tab::Problems,
        Tab::Animation,
        Tab::Ui,
        Tab::Mixer,
        Tab::Profiler,
        Tab::Project,
        Tab::Quality,
        Tab::Memory,
        Tab::Accessibility,
        Tab::Localization,
        Tab::Net,
        Tab::Saves,
        Tab::Story,
        Tab::Kit,
        Tab::Level,
    ];

    pub fn title(self) -> String {
        let (glyph, name) = match self {
            Tab::Scene => (icon::CUBE_TRANSPARENT, "Scene"),
            Tab::Game => (icon::GAME_CONTROLLER, "Game"),
            Tab::Level => (icon::GRID_FOUR, "Level"),
            Tab::Animation => (icon::PERSON_SIMPLE_WALK, "Animation"),
            Tab::Hierarchy => (icon::TREE_STRUCTURE, "Hierarchy"),
            Tab::Inspector => (icon::SLIDERS_HORIZONTAL, "Inspector"),
            Tab::Assets => (icon::FOLDER_OPEN, "Assets"),
            Tab::Mixer => (icon::FADERS_HORIZONTAL, "Mixer"),
            Tab::Quality => (icon::SPEEDOMETER, "Quality"),
            Tab::Memory => (icon::MEMORY, "Memory"),
            Tab::Console => (icon::TERMINAL, "Console"),
            Tab::Problems => (icon::WARNING, "Problems"),
            Tab::Ui => (icon::LAYOUT, "UI"),
            Tab::Accessibility => (icon::EYE, "Accessibility"),
            Tab::Localization => (icon::TRANSLATE, "Localization"),
            Tab::Project => (icon::TROPHY, "Project"),
            Tab::Profiler => (icon::PULSE, "Profiler"),
            Tab::Net => (icon::WIFI_HIGH, "Net"),
            Tab::Saves => (icon::FLOPPY_DISK, "Saves"),
            Tab::Story => (icon::FILM_STRIP, "Story"),
            Tab::Kit => (icon::PUZZLE_PIECE, "Kit"),
        };
        format!("{glyph}  {name}")
    }
}

/// Asset selected in the Assets panel (shown in the Inspector).
#[derive(Clone, Debug, PartialEq)]
pub enum AssetSel {
    Model(String),
    Material(String),
    Prefab(String),
    Sprite(String),
    /// A particle effect, by name (`particles/<name>`).
    Particles(String),
    /// A sound or music track (`sounds/x`, `music/x`): the audio inspector.
    Audio(String),
    /// A surface palette (`surfaces/<name>`, issue #367).
    Palette(String),
}

/// Everything panels ask the app to do (applied after the UI pass).
pub enum Cmd {
    Select(Option<Vec<usize>>),
    SelectAsset(AssetSel),
    /// A dropped decal: the projector, and the entity it makes `static`.
    AddDecal(Box<Entity>, Option<Vec<usize>>),
    Create {
        parent: Option<Vec<usize>>,
        entity: Box<Entity>,
    },
    Delete(Vec<usize>),
    Duplicate(Vec<usize>),
    /// GameObject › Wrap Selection in a Cell: a room around the selected
    /// entities, its children (issue #377).
    WrapInCell,
    Reparent {
        from: Vec<usize>,
        to: Option<Vec<usize>>,
    },
    /// Take entities, in the order of the tree, to a place among the children
    /// of `to` (`None`: the root): before its number `at`, or after the last.
    Move {
        paths: Vec<Vec<usize>>,
        to: Option<Vec<usize>>,
        at: usize,
    },
    /// The same among the roots of a level in several files, into the file
    /// `whose` of it (counted as in `MoveToFile`).
    MoveInFile {
        paths: Vec<Vec<usize>>,
        at: usize,
        whose: usize,
    },
    MakePrefab(Vec<usize>, String),
    /// Instances of a prefab in the place of these entities; `keep`, with what
    /// is different in each as its overrides.
    ReplaceWith {
        paths: Vec<Vec<usize>>,
        logical: String,
        keep: bool,
    },
    /// A new prefab of this name (without `prefabs/`) that is a variant.
    MakeVariant(VariantOf, String),
    Unpack(Vec<usize>),
    /// The part `name` that `instance` does without is in it again, below the
    /// one at `under` in its tree.
    PutBack {
        instance: Vec<usize>,
        under: Vec<usize>,
        name: String,
    },
    EditPrefab(String),
    ExitPrefab,
    Focus(Vec<usize>),
    Copy(Vec<usize>),
    Paste,
    /// The values of a component or a block of the active entity as text, and
    /// the clipboard's onto the same one of every entity selected.
    CopyValues(crate::multi::clip::Part),
    PasteValues(crate::multi::clip::Part),
    /// Say this in a toast.
    Warn(String),
    /// The Kit tab and its keys (issue #370).
    Kit(crate::kit::KitCmd),
    /// Bake every asset again, whatever the bake's stamp says (Unity's
    /// Assets › Reimport All).
    ReimportAll,
    Open(Dialog),
    AddAsset(AssetPayload, Option<Vec3>),
    /// Asset dropped on a hierarchy row: create it as that entity's child,
    /// at the parent's origin.
    AddAssetUnder(AssetPayload, Vec<usize>),
    /// This material goes on that model (a drop).
    PutMaterial(crate::dress::Target, String),
    SaveMaterial(String),
    /// Ring a ripple out on the water surface of the entity at this path.
    DropRipple(Vec<usize>),
    /// A new material file; `Some(path)` also gives it to that entity's
    /// model (the Inspector's "+" beside Material).
    NewMaterial(String, Box<MaterialDef>, Option<Vec<usize>>),
    CreateProxy(String, pipeline::Primitive, bool),
    SaveProxy(String, pipeline::Primitive),
    RetargetModel(String, String),
    /// Bake (`Some`) or stop baking (`None`) ambient occlusion into a
    /// model's vertex colors: the manifest's `ao` (the watcher rebakes).
    SetModelAo(String, Option<pipeline::AoBake>),
    /// The levels of detail the bake makes of a model (`[models.*] lods`), or
    /// none. Name without `models/`.
    SetModelLods(String, Option<pipeline::simplify::LodGenDecl>),
    /// The strip along a model's sharp edges (`relief_edges`), or none.
    SetModelRelief(String, Option<Box<pipeline::relief::ReliefEdgesDecl>>),
    /// A texture's manifest `formats` entry for one platform (`None`: the
    /// platform's default).
    SetTextureFormat(String, pipeline::Platform, Option<String>),
    /// A texture's `quality` or `min_psnr` (`None` removes it).
    SetTextureKey(String, &'static str, Option<String>),
    /// A sprite's mipmap chain (`mipmaps`, `mip_alpha`; `None`: none).
    SetSpriteMipmaps(String, Option<trino_core::mip::MipAlpha>),
    /// What a sprite's texels are (`kind`, issue #365).
    SetSpriteKind(String, pipeline::texture::TexKind),
    /// A sprite's color-vision icon (`cvd_icon`, issue #96).
    SetSpriteIcon(String, Option<String>),
    /// A sound's `quality`, `stream`, `loop` or `bus` (`None` removes it).
    SetAudioKey(String, &'static str, Option<String>),
    /// One platform's `codec` or `sample_rate` entry of a sound (`None`:
    /// the default).
    SetAudioPlatform(String, &'static str, pipeline::Platform, Option<String>),
    /// Put an asset (`models/x`, `sprites/x`, ...) in these groups (empty
    /// or `["boot"]`: boot); new groups are declared (`cargo xtask assets
    /// group`).
    SetAssetGroups(String, Vec<String>),
    /// Declare `[groups.<name>]`.
    AddGroup(String),
    /// Play a sound's master (`None`) or a platform's decode on the PC.
    PlayAudio(String, Option<pipeline::Platform>),
    StopAudio,
    OpenScene(PathBuf),
    NewScene(String),
    /// File › Open Scene (Ctrl+O): the scene picker.
    PickScene,
    /// File › Save As: the open scene under a new name
    /// (`scenes/<name>.scene.ron`); the old file stays.
    SaveSceneAs(String),
    /// The level in several files (issue #337): another of them, a new one or
    /// one that is there; off the list again, its file staying.
    AddPart(String),
    RemovePart(usize),
    /// These entities as roots of one of the level's files (0: its own, `i`
    /// its part `i - 1`).
    MoveToFile(Vec<Vec<usize>>, usize),
    /// Which of them new entities go in, counted the same.
    ActiveFile(usize),
    /// A part out of the views and the Hierarchy, or back in them.
    PutAway(usize, bool),
    /// File › Revert: the open document as its file has it (unsaved edits
    /// dropped, as an undoable step).
    Revert,
    /// Nothing selected, no asset shown: the Inspector on the scene's
    /// settings (Edit › Scene Settings).
    SceneSettings,
    /// GameObject › Create Empty (`true`: as the active entity's child).
    CreateEmpty(bool),
    /// GameObject › Move To View: the selection to the Scene view's pivot.
    MoveToView,
    /// GameObject › Align With View: the active entity where the Scene
    /// view's eye is, looking where it looks.
    AlignWithView,
    /// GameObject › Align View to Selected: the Scene view looks along the
    /// active entity's forward axis.
    AlignViewToSelected,
    /// The Scene view through the camera of an entity (issue #339), or its own
    /// again.
    LookThrough(Option<crate::carried::CameraAt>),
    /// The scene's game camera (`environment.camera`) takes the Scene
    /// view's eye and pivot / the Scene view takes the game camera's.
    CameraToView,
    ViewToCamera,
    /// Window › Reset Layout: the default panel layout.
    ResetLayout,
    /// Open a folder, a file or a page with the system's handler.
    Reveal(PathBuf),
    /// File › Open Project: back to the project launcher.
    CloseProject,
    /// File › Exit.
    Quit,
    /// File › Save All: every open document with unsaved edits.
    SaveAll,
    /// Edit › Rename (F2): the active entity's name, in the Hierarchy.
    Rename,
    /// Edit › Play / Stop (Ctrl+P).
    TogglePlay,
    Export(PathBuf),
    Save,
    Undo,
    Redo,
    /// Ctrl/Shift+click: add to / remove from the selection.
    ToggleSelect(Vec<usize>),
    SelectMany(Vec<Vec<usize>>),
    SelectAll,
    /// Delete / duplicate everything selected.
    DeleteSelection,
    DuplicateSelection,
    /// The same, with the copies where their originals are.
    DuplicateInPlace,
    /// Everything selected on the clipboard, as RON.
    CopySelection,
    /// What was on the clipboard, in the open document.
    PasteEntities(Box<Clip>),
    /// The children of what is selected, in its place.
    SelectChildren,
    /// Everything the Hierarchy's search finds.
    SelectMatching,
    Align(usize, crate::ops::AlignTo),
    Distribute(usize),
    /// Array: `count` copies of the active entity, `step` apart.
    ArrayCopies {
        count: usize,
        step: [f32; 3],
    },
    /// Drop the selection onto the surface below (End).
    DropToSurface,
    /// Push an instance's overrides into its prefab.
    ApplyOverrides(Vec<usize>),
    /// Of what the instance changes in its prefab, one thing: written into the
    /// prefab, or the prefab's own again.
    ApplyChange(Vec<usize>, trino_scene::Change),
    RevertChange(Vec<usize>, trino_scene::Change),
    /// All that these instances change is the prefabs' own again.
    RevertOverrides(Vec<Vec<usize>>),
    /// The in-memory library prefab changed (in-place editing): write it.
    SavePrefab(String),
    PlayHere,
    StopPlayHere,
    /// Hold what is playing (Play here, or a game that takes it), or let it
    /// go on.
    PausePlay,
    /// One update of what is playing, held before and after it.
    StepPlay,
    /// Build the game for the Web and open it in the default browser
    /// (`cargo xtask run web`); Stop ends the local server.
    RunInBrowser,
    /// Write a ready-to-deploy Web package (`cargo xtask build web --release
    /// --out <dir>`): index.html, trino.js, trino.wasm, assets.
    ExportWeb(PathBuf),
    /// Files dropped on the window: models / sprites to import.
    ImportFiles(Vec<PathBuf>),
    FocusTab(Tab),
    /// Scene view: switch between perspective and (near-)orthographic.
    ToggleOrtho,
    /// Scene tabs: bring open scene `n` (index into `open_docs`) to front,
    /// or close it.
    SwitchScene(usize),
    CloseScene(usize),
    /// Write an impostor's settings (`assets/impostors/<name>.impostor.ron`).
    SaveImpostor(String, pipeline::impostor::ImpostorDef),
    /// Render it: atlases, tables and manifest entries (the same bake as
    /// `cargo xtask impostor bake <name>`).
    BakeImpostor(String),
    /// Bake a clip's pose into a static model (Animation › Console pose;
    /// the same as `cargo xtask model pose`).
    /// A new particle effect (`assets/shared/particles/<name>.particles.ron`
    /// + `[particles.<name>]`), like `cargo xtask particles new`.
    NewParticles(String),
    ExportPose {
        model: String,
        clip: Option<String>,
        time: f32,
        name: String,
    },
    /// A clip's timeline events (Animation › Events; the manifest's
    /// `events.<clip>`).
    SetClipEvents {
        model: String,
        clip: String,
        events: Vec<(f32, String)>,
    },
    /// The clips whose root motion the bake extracts (Animation › Root
    /// motion; the manifest's `root_motion`).
    SetRootMotion {
        model: String,
        clips: Vec<String>,
    },
}

/// F1: every shortcut, grouped. The Scene view's are Unity's.
pub const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Scene view (Unity's navigation)",
        &[
            ("Alt + left drag", "Orbit around the pivot"),
            ("Middle drag", "Pan (Ctrl+Alt + left drag too)"),
            ("Alt + right drag", "Zoom (right or down: in)"),
            ("Wheel", "Zoom"),
            (
                "Hold right button",
                "Look around; WASD move, Q/E down/up, Shift faster, wheel sets the speed",
            ),
            (
                "Arrow keys",
                "Walk forward / back / sideways (Shift faster)",
            ),
            ("F", "Frame the selection (it becomes the pivot)"),
            ("Q", "View tool: a left drag pans"),
            ("W / E / R", "Move / Rotate / Scale tool"),
            ("T", "Shape tool: colliders, lights, props, the sun"),
            (
                "Shift + click / drag",
                "Shape tool, on a path's line: add a point there",
            ),
            (
                "Ctrl + click / Del",
                "Shape tool, on a path's point: delete the point",
            ),
            (
                "X / Z",
                "World or local axes / pivot at the active entity or the center",
            ),
            ("Ctrl (while dragging)", "Toggle snapping"),
            ("V (hold)", "Move tool: drag by a vertex, onto a vertex"),
            (
                "Ctrl+Shift (hold)",
                "Move tool: drag the middle over surfaces",
            ),
            (
                "Click",
                "Take what is drawn under the pointer; a pin in its circle wins",
            ),
            ("Click again", "Take the next thing behind, and round"),
            (
                "Left drag on empty space",
                "Box select: what has its origin inside, seen or not (Shift or Ctrl adds)",
            ),
            ("Ctrl/Shift + click", "Add to / remove from the selection"),
            ("1 / 3 / 7 (+Ctrl)", "Front / right / top view (opposite)"),
            ("5", "Perspective / orthographic"),
            ("G", "Toggle the grid"),
            ("L", "Level lights, or a plain light at the camera"),
            ("I", "Show or hide the pins of empty entities"),
            ("Axis widget", "Drag: orbit. Click an axis: look along it"),
            (
                "[ / ]",
                "Kit tab: turn the picked part, or the selected parts",
            ),
            ("B", "Kit tab: the next variant"),
            ("N", "Kit tab: the selected parts become the picked one"),
        ],
    ),
    (
        "Hierarchy",
        &[
            (
                "Drag onto a row",
                "Put the entity, or the selection it is in, under it",
            ),
            (
                "Drag between rows",
                "Put it there; further left is a level up",
            ),
            ("Shift + click", "Select from the active entity to the row"),
            ("Ctrl + click", "Add to / remove from the selection"),
            (
                "Enter in the search",
                "Select all it finds (tag: kind: has: field: ask for more than names)",
            ),
        ],
    ),
    (
        "File and edit",
        &[
            ("Ctrl+N / Ctrl+O", "New scene / open scene"),
            ("Ctrl+S / Ctrl+Shift+S", "Save / save as"),
            ("Ctrl+Z / Ctrl+Y", "Undo / redo"),
            ("Ctrl+D / Ctrl+Shift+D", "Duplicate / duplicate in place"),
            (
                "Ctrl+C / Ctrl+X / Ctrl+V",
                "Copy / cut / paste the selection as RON text (works with AI chats)",
            ),
            ("Del", "Delete"),
            ("F2", "Rename"),
            ("Ctrl+A / Shift+D", "Select all / deselect all"),
            ("Shift+C", "Select the children of the selection"),
            ("Esc", "Deselect (the Inspector shows the scene's settings)"),
            ("Ctrl+K", "Command palette (every action, searchable)"),
        ],
    ),
    (
        "Objects",
        &[
            ("Ctrl+Shift+N", "Create an empty entity"),
            ("Alt+Shift+N", "Create an empty child of the selection"),
            ("Shift+A", "Create a fake object"),
            ("Ctrl+Alt+F", "Move the selection to the view's pivot"),
            ("Ctrl+Shift+F", "Align the selection with the view"),
            ("End", "Drop the selection onto the surface below"),
        ],
    ),
    (
        "Play",
        &[
            ("Ctrl+P", "Play / stop (a separate process)"),
            ("Ctrl+Shift+P", "Play here (in the Game view) / stop"),
            ("Esc", "Stop playing here"),
            ("F9 / F10", "Pause or go on / play one step"),
            ("F1", "This window"),
        ],
    ),
];

/// File › Open Scene: the project's scenes, filtered as you type.
pub struct ScenePicker {
    pub filter: String,
    pub scenes: Vec<PathBuf>,
    /// The row Enter opens (an index into the filtered list).
    pub cursor: usize,
}

impl ScenePicker {
    pub fn new(root: &Path) -> Self {
        ScenePicker {
            filter: String::new(),
            scenes: crate::scenes::list(root),
            cursor: 0,
        }
    }
}

/// Where leaving the editor leads once unsaved edits are dealt with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Leave {
    /// The window closes.
    Quit,
    /// Back to the project launcher.
    Launcher,
    /// The window closes and the updated editor starts on this project.
    Restart,
    /// A scene tab in the background closes: the one at
    /// `App::closing_tab` (a path, not an index: the tabs may move while
    /// the question shows).
    Tab,
}

/// What the products of the open scene are made from (issue #381), for
/// `target`; `assets` counts the project's baked files.
fn products_work(
    project: &Project,
    lib: &Noted<Library>,
    doc: &Doc,
    (sources, assets): (&mut crate::products::Sources, (u64, u64)),
    target: trino_scene::Target,
) -> crate::products::Work {
    let file = doc.path.strip_prefix(&project.root).unwrap_or(&doc.path);
    let models = project.models.values();
    crate::products::Work {
        lib: lib.shared(),
        models: models
            .map(|m| (m.logical.clone(), m.tmdl.clone()))
            .collect(),
        meshes: sources.get(assets, &project.root, target),
        root: project.root.clone(),
        file: file.to_string_lossy().into_owned(),
        target,
    }
}

/// The project's name for the window title: `trino.toml`'s `[project]
/// name`, else the folder's.
fn project_name(root: &Path) -> String {
    let named = pipeline::ship::Ship::load(root)
        .map(|s| s.name)
        .unwrap_or_default();
    if !named.is_empty() {
        return named;
    }
    std::path::absolute(root)
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "project".into())
}

/// `scenes/<stem>.scene.ron`, or `<stem>-2`, `-3`... : the first no file
/// has.
fn unused_scene_path(root: &Path, stem: &str) -> PathBuf {
    let mut path = crate::scenes::path_for(stem);
    let mut n = 2;
    while root.join(&path).exists() {
        path = crate::scenes::path_for(&format!("{stem}-{n}"));
        n += 1;
    }
    path
}

/// Can these be in the document of `kind`? A prefab is in none of its own
/// parts, however many prefabs down.
pub(crate) fn no_circle(lib: &Library, kind: &DocKind, entities: &[Entity]) -> Result<(), String> {
    fn find<'a>(lib: &Library, e: &'a Entity, logical: &str) -> Option<&'a str> {
        let inst = e.prefab.as_ref();
        if let Some(i) = inst.filter(|i| lib.contains(&i.path, logical)) {
            return Some(&i.path);
        }
        let says = inst.into_iter().flat_map(|i| &i.overrides);
        let mut under = says.flat_map(|o| &o.added).chain(&e.children);
        under.find_map(|e| find(lib, e, logical))
    }
    let DocKind::Prefab { logical, .. } = kind else {
        return Ok(());
    };
    match entities.iter().find_map(|e| find(lib, e, logical)) {
        None => Ok(()),
        Some(it) if it == logical => Err("a prefab cannot contain itself".into()),
        Some(it) => Err(format!(
            "`{it}` has `{logical}` in it, or comes from it: a prefab cannot contain itself"
        )),
    }
}

/// `text` in the place of what `path` has, all of it or none: written beside
/// and renamed, as autosave does. A link goes on naming the file it did, and a
/// file that is kept from being written stays. Where no new file can be put
/// (a folder that only reads, a link to a file that is not there) the text is
/// written where it is.
fn replace_file(path: &Path, text: &str) -> std::io::Result<()> {
    let to = match std::fs::canonicalize(path) {
        Ok(to) => to,
        // (Writing through such a link makes the file it names.)
        Err(_) if std::fs::read_link(path).is_ok() => return std::fs::write(path, text),
        Err(_) => path.to_path_buf(),
    };
    if to.exists() {
        std::fs::OpenOptions::new().write(true).open(&to)?;
    }
    match crate::autosave::write_whole(&to, text) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && to.is_file() => {
            std::fs::write(&to, text)
        }
        done => done,
    }
}

/// The text of a prefab's file, to open it or to write over it. Not when it can not
/// be read (the marks of a merge, say): the library still has the one before it.
pub(crate) fn prefab_text(file: &Path) -> Result<String, String> {
    let not = |e: &dyn std::fmt::Display| {
        let file = file.display();
        Err(format!(
            "{file} can not be read, and stays as it is. Correct it first: {e}"
        ))
    };
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        // (Written in UTF-16 by another program, say.)
        Err(e) => return not(&e),
    };
    match Prefab::from_ron(&text) {
        Err(e) if !text.is_empty() => not(&e),
        _ => Ok(text),
    }
}

/// A document's file text as its scene (a prefab is a one-root scene).
pub(crate) fn parse_doc(kind: &DocKind, text: &str) -> Result<Scene, String> {
    match kind {
        DocKind::Scene => Scene::from_ron(text),
        DocKind::Prefab { logical, variant } => {
            let prefab = Prefab::from_ron(text)?;
            crate::doc::same_sort(logical, *variant, &prefab)
                .map_err(|e| format!("{e}: go back to the scene and open it again"))?;
            Ok(crate::doc::scene_of(logical, &prefab))
        }
    }
}

/// Open a folder, a file or a URL with the system's handler (the file
/// manager, the browser).
pub fn open_with_system(target: &Path) -> Result<(), String> {
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(opener)
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot open {}: {opener}: {e}", target.display()))
}

/// The longest side of a sprite's thumbnail (the Assets grid, the
/// Inspector's header).
const SPRITE_THUMB: usize = 256;

/// What Play runs: `cargo`'s arguments (run in the project's folder) and
/// the name the menu shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayCommand {
    pub args: Vec<String>,
    pub label: String,
}

/// The command behind Play for the project at `root`.
///
/// - `scene`: the engine's scene player (`trino-app-pc`, which reads
///   `TRINO_SCENE`). In a project outside the engine it is built in the
///   engine's tree (`engine`) and run in the project's folder, so it
///   plays the project's scenes with the project's assets.
/// - the game: the engine's demo in its own checkout, else the project's
///   desktop crate (`[pc] package`, default `<name>-pc`) and in it the
///   game's binary: what `cargo xtask run pc --project` runs. It takes the
///   profile the project builds its game with ([`built_in_release`]), so
///   Play starts from that build instead of compiling the game anew.
pub fn play_command(
    root: &Path,
    engine: &Path,
    scene: bool,
    trace: bool,
) -> Result<PlayCommand, String> {
    let mut args = vec!["run".to_string()];
    let external = root.join("trino.toml").is_file();
    let label = if !external {
        args.extend(["-p".into(), "trino-app-pc".into()]);
        if scene {
            "the scene player"
        } else {
            "castle64"
        }
        .to_string()
    } else if scene {
        args.extend([
            "--manifest-path".into(),
            engine.join("Cargo.toml").display().to_string(),
            "-p".into(),
            "trino-app-pc".into(),
        ]);
        "the scene player".to_string()
    } else {
        let ship = pipeline::ship::Ship::load(root)?;
        let package = ship.pc_package().ok_or(
            "trino.toml names no [project] name or [pc] package: which crate is the game?",
        )?;
        // A crate with the game beside its tools: cargo needs the game named.
        let bin = pipeline::ship::pc_bin(root, &package, &ship.name);
        let name = bin.as_ref().map_or(package.clone(), |b| b.name.clone());
        if built_in_release(root, &name) {
            args.push("--release".into());
        }
        args.extend(pipeline::ship::PcBin::run_args(bin.as_ref(), &package));
        name
    };
    // The engine's zones are a feature of the engine's own app; a project's
    // crate decides its own (`cargo trino run pc --trace`).
    if trace && (!external || scene) {
        args.extend(["--features".into(), "trino-core/trace".into()]);
    }
    Ok(PlayCommand { args, label })
}

/// Whether the project at `root` builds `bin` in the release profile: its
/// `target/release` holds the game and `target/debug` holds none, or an
/// older one. (A project whose own run script builds with `--release`
/// would otherwise wait minutes for a second, unoptimized build.)
pub fn built_in_release(root: &Path, bin: &str) -> bool {
    // Where the child cargo will build: the editor's own `CARGO_TARGET_DIR`
    // reaches it too (an editor started by `cargo xtask editor`).
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| root.join("target"), |dir| root.join(dir));
    let built = |profile: &str| {
        let exe = format!("{bin}{}", std::env::consts::EXE_SUFFIX);
        std::fs::metadata(target.join(profile).join(exe))
            .and_then(|m| m.modified())
            .ok()
    };
    match (built("release"), built("debug")) {
        (Some(release), Some(debug)) => release > debug,
        (release, _) => release.is_some(),
    }
}

/// Whether the project at `root` has a game of its own to run: a desktop
/// crate in its workspace. Play then runs the game, as its player would
/// start it (a game that builds its world in code has no scene to play).
pub fn has_game(root: &Path) -> bool {
    pipeline::ship::Ship::load(root).is_ok_and(|ship| {
        root.join("trino.toml").is_file()
            && ship
                .pc_package()
                .is_some_and(|p| pipeline::ship::pc_bin(root, &p, &ship.name).is_some())
    })
}

/// The platform the Game view starts on: the N64 (the design ceiling), or
/// a project's first platform when it leaves the N64 out. A PC-only game
/// then previews, and plays, with the PC's look.
pub fn start_profile(root: &Path) -> (SimProfile, trino_core::HwTier) {
    let n64 = (SimProfile::N64, trino_core::HwTier::Base);
    let platforms = pipeline::ship::Ship::load(root)
        .map(|s| s.platforms)
        .unwrap_or_default();
    if platforms.iter().any(|p| p == "n64") {
        return n64;
    }
    platforms
        .iter()
        .find_map(|p| SimProfile::parse_tier(p))
        .unwrap_or(n64)
}

/// The engine this editor was built from (its checkout: the scene player
/// and xtask live there).
pub fn engine_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// What the clipboard was asked for.
enum PasteTo {
    /// An entity, for the scene.
    Scene,
    /// The values of a component, for the entities of that selection.
    Values(crate::multi::clip::Part, u64),
}

/// How many passes the clipboard's text may take to come.
const PASTE_WAIT: u64 = 3;

/// The work of a frame that a large scene must not make larger: what the
/// tests of its budget count.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tally {
    /// Items of the scene resolved again.
    pub resolved: usize,
    /// Rows of the Hierarchy laid out.
    pub rows: usize,
    /// Cards of the Assets grid laid out.
    pub cards: usize,
    /// Lists of a tab of the Assets grid made again, and choices of its
    /// cards.
    pub listed: usize,
    pub filtered: usize,
    /// Pictures of assets made.
    pub pictures: usize,
    /// Platform budgets made in the frame.
    pub budgets: usize,
}

/// The manifest the budgets cut decals with, by what the assets were.
type ManifestKept = ((u64, u64), Option<std::sync::Arc<pipeline::Manifest>>);

/// Where a stroke's entity is, and that entity with its `paint:` line (`None`
/// when the scene names the file already). An error when no entity has its name
/// any more, or the line has no place in the scene.
fn named_by(
    scene: &trino_scene::Scene,
    lib: &trino_scene::Library,
    f: &crate::tools::brush::PaintedFile,
) -> Result<(Vec<usize>, Option<trino_scene::Entity>), String> {
    let gone = || format!("`{}` is not in the scene (renamed or deleted?)", f.item);
    let owner = f.owner_in(scene).ok_or_else(gone)?;
    if f.named {
        return Ok((owner, None));
    }
    let mut entity = scene.get(&owner).ok_or_else(gone)?.clone();
    match f.kind {
        crate::tools::brush::PaintKind::Mask => {
            entity.set_paint(&f.owner_name, &f.item, &f.path, lib)?
        }
        crate::tools::brush::PaintKind::Plants => match &mut entity.foliage {
            Some(foliage) => foliage.paint = Some(f.path.clone()),
            None => return Err(format!("`{}` has no `foliage`", f.item)),
        },
    }
    Ok((owner, Some(entity)))
}

/// A paint file written since a document's last save: what the save left and
/// what the editor wrote since (`None`: no file).
type Unsaved = (Option<Vec<u8>>, Option<Vec<u8>>);

/// What the Story tab's check reads besides `stories/`, and whether with
/// its subfolders.
const STORY_SOURCES: [(&str, bool); 3] = [
    ("assets", false),
    ("assets/n64", true),
    ("assets/3ds", true),
];

/// Asks the text files' watcher to follow one more folder (a scene opened
/// from outside `scenes/`), with its subfolders when `true`. It owns the
/// watcher.
pub(crate) type WatchFolder = Box<dyn FnMut(&Path, bool) -> bool>;

pub struct App {
    pub project: Project,
    pub lib: Noted<Library>,
    /// The collision meshes runs stand on, kept between asset changes.
    ground: pipeline::collision::GroundCache,
    pub doc: Doc,
    /// Scene document (and its camera) parked while a prefab is open.
    pub parked: Option<Doc>,
    /// Other open scenes (tabs), not in front.
    pub open_docs: Vec<Doc>,
    /// The Problems tab (issue #335).
    pub problems: crate::panels::problems::Problems,
    /// Unsaved edits kept on the side (`crate::autosave`): a person's
    /// session, or `TRINO_EDITOR_AUTOSAVE`.
    pub autosave: Option<crate::autosave::Autosave>,
    /// What an editor that died left, until it is dealt with.
    pub left: Vec<crate::autosave::Left>,
    /// Command palette (Ctrl+K): open + query.
    pub palette: Option<String>,
    /// A clip being recorded for the docs: the pointer and caption drawn
    /// over the editor.
    #[cfg(test)]
    pub demo: Option<crate::ui_tests_shell::Demo>,
    /// File › Open Scene (Ctrl+O), while it shows.
    pub scene_picker: Option<ScenePicker>,
    /// The Scene view each open scene was left with (by file), so a tab
    /// comes back the way it was framed.
    scene_cams: std::collections::HashMap<PathBuf, crate::gizmo::OrbitCam>,
    /// The Scene view's switches as the project keeps them.
    kept_choice: ViewChoice,
    /// File › Open Project asked for the launcher (`main`'s shell takes
    /// it, once nothing unsaved is left behind).
    pub close_project: bool,
    /// Leaving with unsaved edits: the question showing (Save / Don't
    /// Save / Cancel), and where the answer leads.
    pub closing: Option<Leave>,
    /// The files it lists, and what they were worked out from: the text of
    /// every file is, which is not for every frame.
    leaving: (Vec<[u64; 3]>, Vec<String>),
    /// The window's close goes through: the question was answered.
    close_confirmed: bool,
    /// The window title as last sent (scene, unsaved mark, project).
    window_title: String,
    /// The project's name (`trino.toml`'s, else its folder's).
    pub project_name: String,
    /// Help › Coming from Unity: the cheat sheet shows.
    pub show_unity: bool,
    /// Updates (Help › Check for Updates).
    pub update: crate::update::Updater,
    /// Why the dialog's command failed: shown in it, which stays open.
    pub dialog_error: Option<String>,
    /// The content the open dialog was first shown on: the entities it names
    /// are those of then.
    pub dialog_of: Option<(u64, u64)>,
    parked_cam: Option<crate::gizmo::OrbitCam>,
    pub asset_sel: Option<AssetSel>,
    /// The scene as the PC sees it (Scene view, picking, inspector).
    pub resolved: Resolved,
    /// The scene as the Game view's profile sees it: that platform's
    /// variants applied (the PC one when it simulates the PC).
    pub resolved_game: Resolved,
    /// The problems of the parts put away.
    pub away: crate::kept::Away,
    // The two views are 10 KB each: on the heap, or one more panel passes `App`'s limit.
    pub scene_view: Box<Viewport>,
    pub game_view: Box<Viewport>,
    pub thumbs: Thumbnailer,
    /// The pictures the panels showed this frame, to be made at its end.
    pub wanted: Wanted,
    pub material_thumbs: std::collections::HashMap<String, (MaterialDef, egui::TextureHandle)>,
    /// Prefab previews keyed by logical path, with the settled content, the
    /// asset generation and the library revision they were rendered at.
    pub prefab_thumbs: std::collections::HashMap<String, ((u64, u64, u64), egui::TextureHandle)>,
    /// Edits waiting for the user to finish interacting before they hit the
    /// disk (dragging a color must not write a file — and rebake — per frame).
    pending_materials: HashSet<String>,
    pending_proxies: std::collections::HashMap<String, pipeline::Primitive>,
    /// Bumped when saved content settles: prefab thumbnails key on it.
    thumb_rev: u64,
    pub log: Log,
    pub cmds: Vec<Cmd>,
    pub dialog: Option<Dialog>,
    pub collapsed: Noted<HashSet<Vec<usize>>>,
    /// Prefab instances expanded in the hierarchy (collapsed by default).
    pub expanded: Noted<HashSet<Vec<usize>>>,
    /// The rows of the hierarchy.
    pub outline: crate::panels::hierarchy::Outline,
    /// What the panels show of the whole scene, and the tree it is of.
    census: (u64, std::sync::Arc<Census>),
    pub renaming: Option<(Vec<usize>, String)>,
    /// The Inspector's name field while it is typed in.
    pub(crate) naming: Option<crate::follow::Naming>,
    /// The Inspector's name field, as it was last drawn.
    pub(crate) name_field: Option<egui::Id>,
    /// Take the keyboard from it: what it is of may be another entity now.
    pub(crate) leave_name: bool,
    /// What an edit did with the references, to be said once it is in.
    pub(crate) followed: Option<trino_scene::follow::Follow>,
    /// The parts of instances that are selected or edited.
    pub parts: crate::parts::Parts,
    pub hierarchy_filter: String,
    /// The document the Hierarchy's search was typed in (it is cleared
    /// when another scene or a prefab comes to the front).
    pub hierarchy_filter_doc: PathBuf,
    /// The selection the Hierarchy last scrolled to and opened the groups
    /// above (it follows a selection made anywhere, once).
    pub hierarchy_revealed: Option<Vec<usize>>,
    pub assets_tab: crate::panels::assets::AssetTab,
    pub assets_filter: String,
    /// The folder each tab of Assets shows (none: all of them).
    pub assets_folders: HashMap<crate::panels::assets::AssetTab, String>,
    /// What the Assets grid lists, kept between frames.
    pub assets_listing: crate::panels::assets::Listing,
    /// The manifest's asset groups and the Memory tab's plans (issue #56).
    pub groups: crate::groups::Groups,
    /// The manifest and the models `lib.model_maps` was made from.
    maps_of: (u64, u64),
    pub level: LevelEditor,
    pub animate: bool,
    /// The entities' particle effects play in the views, with the animations.
    pub effects: bool,
    pub anim_start: Instant,
    /// The clips' clock where a test puts it: a pose is then of a chosen time.
    #[cfg(test)]
    pub(crate) clip_time: Option<f32>,
    rev: u64,
    /// Raised with `rev` by a change of the scene or of an asset only.
    scene_rev: u64,
    /// The content the views were last told of: (document, library).
    seen: (u64, u64),
    pub(crate) kept: Kept,
    kept_game: Kept,
    /// What the Inspector's reference pickers offer.
    pub names: crate::panels::props::Names,
    /// `resolved_game` is a copy of `resolved`.
    pub(crate) game_is_pc: bool,
    /// It is of a frame before, when the Game view was last seen.
    pub(crate) game_behind: bool,
    /// What the views look up in `resolved`, and in `resolved_game` when it
    /// is not a copy.
    pub(crate) index: Index,
    index_game: Index,
    /// What the frame did that can grow with the scene.
    #[cfg(test)]
    pub tally: Tally,
    pub(crate) play: Option<crate::game_process::GameProcess>,
    /// What the Play button runs and where the game starts, as the person
    /// picked for this project ([`App::play_mode`]).
    pub play_choice: PlayChoice,
    /// Pause and Step of the running game ([`crate::play_game`]).
    pub(crate) play_link: Option<GameLink>,
    /// Play waits for the project's command after the save it made.
    pub(crate) play_waits: Option<PlayMode>,
    /// The project's own command after a save (`[editor] after_save`).
    pub after_save: crate::after_save::AfterSave,
    /// Leaving waits for that command ([`App::leave_window`]).
    closing_waits: bool,
    /// The project has a desktop crate of its own ([`has_game`]).
    pub has_game: bool,
    /// The platforms the project ships on: what its cost readouts show.
    pub ships: crate::budget::Ships,
    /// What "Play the game" runs, as last read from the project's files
    /// ([`App::game_command`]).
    game_cmd: Option<(std::time::Instant, Result<PlayCommand, String>)>,
    /// A Web export running (`Cmd::ExportWeb`) and where it writes.
    export: Option<(Child, PathBuf)>,
    pub(crate) asset_events: Receiver<pipeline::watch::Changed>,
    /// Counts the changes of a master of `assets/` a console's bake may read
    /// (its override, which rebakes nothing of the PC's), for
    /// [`crate::products::Sources`].
    pub(crate) sources_rev: u64,
    /// Counts changes of the files the products read beside the scene
    /// ([`crate::products::FOLDERS`]); not the assets' generation, which
    /// uploads and bakes everything again.
    products_rev: u64,
    product_sources: crate::products::Sources,
    _asset_watcher: Box<dyn std::any::Any>,
    pub(crate) file_events: Receiver<Vec<PathBuf>>,
    /// The text files' watcher, asked to follow one more folder (a scene
    /// opened from outside `scenes/`). It owns the watcher.
    pub(crate) watch_folder: WatchFolder,
    /// What the file watcher follows: what `App::new` registered, and the
    /// folders [`App::watch_folder`] added since.
    watched: crate::scenes::Watched,
    /// Last known text per watched file — our own writes and what we
    /// loaded (echo guard + "did the content actually change" filter).
    written: std::collections::HashMap<PathBuf, String>,
    /// What the brush last wrote in each paint file, by its path from the
    /// project (`None`: taken away), and the content whose paint folders are
    /// followed.
    painted: std::collections::HashMap<String, Option<Vec<u8>>>,
    /// Per document, the paint files written since its last save.
    unsaved_paint: BTreeMap<PathBuf, BTreeMap<String, Unsaved>>,
    painted_of: Option<crate::kept::Content>,
    /// The window was asked for the clipboard: what for, and in which pass.
    pasting: Option<(PasteTo, u64)>,
    /// What the Inspector keeps of the whole selection.
    pub watch: crate::multi::Watch,
    frames: u64,
    smoke_frames: Option<u64>,
    screenshot: Option<(u64, PathBuf)>,
    screenshot_requested: bool,
    last_frame: Instant,
    pub fps: f32,
    pub show_shortcuts: bool,
    dock: Option<egui_dock::DockState<Tab>>,
    /// A tab to bring to front on the next frame (Play here -> Game).
    focus_tab: Option<Tab>,
    /// Play here walks the hero with the engine's character controller and
    /// draws its debug overlay (issue #66; `TRINO_EDITOR_PHYSICS=sim`).
    pub simulate_controller: bool,
    /// The cells whose physics the Scene view treats as loaded (issue #115,
    /// bits; `TRINO_EDITOR_PHYSICS_CELLS=0b011`).
    pub physics_cells: u64,
    /// The doors the views show open (issue #377; View › Preview doors open,
    /// a portal's Preview open, `TRINO_EDITOR_DOORS=open`).
    pub doors: crate::interior::DoorPreview,
    /// Dev hook `TRINO_EDITOR_PLAY=here`: start Play here on the first frame.
    play_here_on_start: bool,
    /// The scene entities' animation graphs (posed in place) and the clock
    /// they last advanced to.
    graph_play: trino_asset_pipeline::anim_graph::GraphPlayback,
    graph_clock: f32,
    /// Dev hook `TRINO_EDITOR_RIPPLE=1`: drop a ripple on the selected
    /// water surface once the scene has resolved (screenshots).
    ripple_hook: bool,
    /// Dev hook `TRINO_EDITOR_INSPECT=<section>`: the Inspector opens that
    /// section and scrolls to it (`platforms`, `lod`, `impostor`).
    pub inspect_focus: Option<String>,
    /// Scroll the Inspector to the platform budget once (a click on the
    /// Game view's budget HUD).
    pub scroll_to_budget: bool,
    /// Inspector › LOD › Preview: (entity, distance) both views draw that
    /// entity's LOD at.
    pub lod_preview: Option<(Vec<usize>, f32)>,
    /// Impostor settings on disk, by name (`assets/impostors/`).
    pub impostor_defs: std::collections::BTreeMap<String, pipeline::impostor::ImpostorDef>,
    /// Atlas previews by impostor name, with the project generation they
    /// were made at.
    pub impostor_thumbs: std::collections::HashMap<String, (u64, egui::TextureHandle)>,
    /// A surface palette's pictures by bake: of a surface, or of its ball
    /// (`None`).
    pub palette_pictures:
        std::collections::HashMap<(String, Option<u8>), (u64, egui::TextureHandle)>,
    /// The surface palette the Inspector edits (issue #367). Boxed: the app
    /// is moved whole.
    pub palette_edit: Option<Box<crate::surface_palette::PaletteEdit>>,
    /// The Animation tab.
    pub anim: crate::anim_panel::AnimPanel,
    /// Where the Animation tab was last drawn, and in which frame: Delete
    /// and Ctrl+Z over it go to its graph.
    pub anim_area: Option<(u64, egui::Rect)>,
    /// The asset generation the scene's animation graphs were built at.
    graph_gen: u64,
    /// The last Ctrl+Z went to the Animation tab's graph.
    graph_undone: bool,
    /// The background tab `Leave::Tab` asks about.
    pub closing_tab: Option<PathBuf>,
    /// Particle effects by name (the manifest's `[particles.*]` files).
    pub particles: Noted<std::collections::BTreeMap<String, pipeline::particles::ParticlesDef>>,
    /// Effects edited in the inspector, written once the user settles.
    pub pending_particles: HashSet<String>,
    /// The particle inspector's live preview.
    pub particles_view: crate::panels::particles::ParticlesView,
    /// A material at its real size (issue #362).
    pub material_preview: crate::material_preview::MaterialPreview,
    /// The texture inspector's measurements and the budget's texture
    /// memory (worker threads, keyed on the manifest).
    pub textures: crate::textures::Textures,
    /// The audio inspector's measurements, the budget's audio memory and
    /// the preview player (issue #53).
    pub audio: crate::audio::AudioView,
    /// The project mix the Mixer tab edits (`assets/audio.toml`).
    pub mixer: crate::audio::MixState,
    /// The quality presets the Quality tab edits (`assets/quality.ron`).
    pub quality: crate::quality::QualityState,
    /// The Accessibility tab's palettes, simulation and checklist.
    pub access: crate::access::AccessState,
    /// The UI tab: the screens (`ui/*.ui.ron`), the open one, its preview.
    pub ui_screens: crate::ui_screens::UiScreens,
    pub story: Box<crate::story_view::StoryView>,
    /// The Localization tab: the string tables, the preview language.
    pub localization: crate::localization::Localization,
    /// The Project tab (issue #61): achievements and packaging.
    pub shipping: crate::shipping::ShippingState,
    /// The Profiler tab (issue #62): traces A and B, the view.
    pub profiler: crate::profiler::ProfilerState,
    /// The Net tab (issue #67).
    pub net: crate::net::NetPanel,
    pub kit: Box<crate::kit::KitState>,
    pub saves: crate::panels::saves::SavesPanel,
    /// Its overlay preview (the engine's list and popup).
    pub shipping_preview: Option<crate::preview::Preview>,
    /// The scene's frame from its camera on every target (variants, LOD and
    /// impostors applied; `budget::BUDGET_TARGETS`), with the content key
    /// it is for.
    pub budgets: Option<(crate::kept::Content, crate::budget::Budgets)>,
    budget_job: crate::later::Later<crate::budget::Budgets>,
    manifest_kept: Option<ManifestKept>,
    /// The scene's products as the Scene and Game views draw them (#381).
    products: [crate::products::Shown; 2],
    /// Ripples dropped on water surfaces from the material inspector
    /// ("Drop a ripple"), aged by the real clock: the views ring them out.
    pub ripples: trino_core::RippleBuffer<{ trino_core::MAX_RIPPLES }>,
    pub ripple_tick: Instant,
    /// What a console draws that the PC bakes don't say, for the budgets:
    /// the console bake of a model with its own source there (an
    /// `assets/n64/...` override), or `None` for a model that platform does
    /// not bake. With the project generation it was read at.
    pub console_models: (u64, std::sync::Arc<ConsoleModels>),
    /// The selection's texel density reading (issue #363).
    pub texel: crate::texel::TexelCache,
    /// eframe's wgpu device (panels with their own preview renderer).
    pub render_state: eframe::egui_wgpu::RenderState,
}

impl App {
    /// [`App::open`] from eframe's creation context (the UI tests).
    #[cfg(test)]
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let render_state = cc
            .wgpu_render_state
            .clone()
            .expect("editor requires the wgpu backend");
        Self::open(&cc.egui_ctx, render_state)
    }

    /// The editor on the project in the working directory (the launcher
    /// changes into a project, then opens it here).
    pub fn open(ctx: &egui::Context, render_state: eframe::egui_wgpu::RenderState) -> Self {
        theme::install(ctx);
        // Relative to the working directory, *without* a `./` prefix: watcher
        // paths are compared component-wise against these.
        let root = PathBuf::new();
        let mut log = Log::new();
        let mut project = Project::new(root.clone());
        for line in project.open_assets() {
            match line {
                Ok(l) => log.info(l),
                Err(e) => log.error(e),
            }
        }
        log_load_errors(&mut log, &project);
        let mut lib = Library::load(&root);
        lib.model_bounds = project.model_bounds();
        let mut ground = pipeline::collision::GroundCache::default();
        lib.collision = ground.meshes(&project.assets_dir());
        lib.model_submeshes = project.model_submeshes();
        lib.model_lods = project.model_lods();
        lib.impostors = pipeline::impostor::baked(&project.assets_dir());
        for e in &lib.errors {
            log.error(e.clone());
        }
        log.info(format!(
            "library: {} material(s), {} prefab(s)",
            lib.materials.len(),
            lib.prefabs.len()
        ));

        // The scene to open: the hook's, the one a person had open last,
        // the engine's showcase, the project's first, or a new one
        // (`crate::scenes::first`).
        let hook = std::env::var("TRINO_EDITOR_SCENE").ok();
        let scene_path = crate::scenes::first(&root, hook.as_deref(), crate::scenes::interactive());
        let mut doc = match std::fs::read_to_string(&scene_path) {
            Ok(text) => match Doc::open(scene_path.clone(), text) {
                Ok(doc) => {
                    log.info(format!("opened {}", scene_path.display()));
                    for why in doc.broken_parts() {
                        log.error(why);
                    }
                    doc
                }
                Err(e) => {
                    // Never an empty document on that path: the first save
                    // would write it over the file that failed to parse.
                    log.error(format!("{}: {e}", scene_path.display()));
                    let free = unused_scene_path(&root, "untitled");
                    log.error(format!(
                        "{} was not opened: fix it, then File › Open Scene (this is a new scene, {})",
                        scene_path.display(),
                        free.display()
                    ));
                    Doc::scene(
                        free.clone(),
                        Scene::new(crate::scenes::stem(&free)),
                        String::new(),
                    )
                }
            },
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                // It exists and cannot be read (permissions, not UTF-8):
                // the same care as a file that does not parse.
                log.error(format!("{}: {e}", scene_path.display()));
                let free = unused_scene_path(&root, "untitled");
                log.error(format!(
                    "{} was not opened (this is a new scene, {})",
                    scene_path.display(),
                    free.display()
                ));
                Doc::scene(
                    free.clone(),
                    Scene::new(crate::scenes::stem(&free)),
                    String::new(),
                )
            }
            Err(_) => {
                log.info(format!(
                    "no scene yet: a new one, written to {} on the first save",
                    scene_path.display()
                ));
                let name = crate::scenes::stem(&scene_path);
                Doc::scene(scene_path, Scene::new(name), String::new())
            }
        };
        let (autosave, left) = crate::autosave::open(&root, &mut log);
        // Dev hook (screenshots/tests): TRINO_EDITOR_SELECT=<name>[,<name>…]
        // selects them (the first is active) and frames it in the Scene view.
        let mut cmds = Vec::new();
        if let Ok(names) = std::env::var("TRINO_EDITOR_SELECT") {
            let mut picked: Vec<Vec<usize>> = Vec::new();
            for name in names.split(',').map(str::trim) {
                doc.scene.walk(|p, e| {
                    if e.name == name && !picked.iter().any(|q| q == p) {
                        picked.push(p.to_vec());
                    }
                });
            }
            doc.select_many(picked);
            if let Some(p) = doc.sel.active() {
                cmds.push(Cmd::Focus(p.clone()));
            }
        }
        // Dev hook: TRINO_EDITOR_OPEN=fake-object | material:<logical> |
        // model:<logical> | prefab:<logical> (edit mode) |
        // audio:<logical>[@pc|n64|3ds|web] — screenshots of dialogs and
        // asset inspectors.
        let mut assets_tab = crate::panels::assets::AssetTab::Models;
        let open = std::env::var("TRINO_EDITOR_OPEN").unwrap_or_default();
        match open.split_once(':') {
            Some(("material", l)) => {
                assets_tab = crate::panels::assets::AssetTab::Materials;
                cmds.push(Cmd::SelectAsset(AssetSel::Material(l.to_string())));
            }
            Some(("model", l)) => cmds.push(Cmd::SelectAsset(AssetSel::Model(l.to_string()))),
            Some(("particles", n)) => {
                assets_tab = crate::panels::assets::AssetTab::Particles;
                let name = n.split_once('@').map_or(n, |(n, _)| n);
                cmds.push(Cmd::SelectAsset(AssetSel::Particles(name.to_string())));
            }
            Some(("prefab", l)) => {
                assets_tab = crate::panels::assets::AssetTab::Prefabs;
                cmds.push(Cmd::EditPrefab(l.to_string()));
            }
            // `audio:music/theme@n64`: the audio inspector, the waveform
            // over that platform's decode.
            Some(("audio", l)) => {
                assets_tab = crate::panels::assets::AssetTab::Audio;
                let l = l.split_once('@').map_or(l, |(l, _)| l);
                cmds.push(Cmd::SelectAsset(AssetSel::Audio(l.to_string())));
            }
            _ if open == "fake-object" => cmds.push(Cmd::Open(Dialog::fake_object(&project))),
            _ if open == "array" => cmds.push(Cmd::Open(Dialog::array())),
            _ => {}
        }
        // Dev hook: TRINO_EDITOR_ASSET_GROUP=<group>[@models|sprites|audio|
        // particles] shows that group's chip in Assets (on that tab).
        let asset_group = std::env::var("TRINO_EDITOR_ASSET_GROUP").ok().map(|g| {
            let (g, tab) = g.split_once('@').unwrap_or((&g, ""));
            use crate::panels::assets::AssetTab;
            match tab {
                "models" => assets_tab = AssetTab::Models,
                "sprites" => assets_tab = AssetTab::Sprites,
                "audio" => assets_tab = AssetTab::Audio,
                "particles" => assets_tab = AssetTab::Particles,
                _ => {}
            }
            g.to_string()
        });
        // Dev hook: TRINO_EDITOR_TEXTURE=sprites/x | fonts/x [@pc|n64|3ds[,zoom]]
        // opens the texture inspector on it (that platform's preview).
        let texture_hook = std::env::var("TRINO_EDITOR_TEXTURE").ok();
        if let Some(t) = &texture_hook {
            assets_tab = crate::panels::assets::AssetTab::Sprites;
            let l = t.split_once('@').map_or(t.as_str(), |(l, _)| l);
            cmds.push(Cmd::SelectAsset(AssetSel::Sprite(l.to_string())));
        }

        let doc_selected = doc.sel.active().cloned();
        let mut scene_view =
            Viewport::new(render_state.clone(), ViewKind::Scene, SimProfile::Native);
        // Dev hook: TRINO_EDITOR_GAME=pc|n64|3ds|web|n64x|3dsnew picks the
        // Game view's profile (n64x: the Expansion Pak, 3dsnew: the New 3DS).
        let (game_profile, game_tier) = std::env::var("TRINO_EDITOR_GAME")
            .ok()
            .and_then(|v| SimProfile::parse_tier(&v))
            .unwrap_or_else(|| start_profile(Path::new("")));
        // The project's snap steps (`assets/editor.ron`).
        let steps = std::fs::read_to_string(crate::tools::snap::Steps::path(&project.root)).ok();
        if let Err(e) = scene_view.tools.read_project(steps.as_deref()) {
            log.toast(Level::Error, e);
        }
        let mut game_view = Viewport::new(render_state.clone(), ViewKind::Game, game_profile);
        game_view.set_tier(game_tier);
        // Dev hook: TRINO_EDITOR_QUALITY=low|medium|high|ultra[,dynres|,fixed]
        // picks the preset the Game view's PC and Web profiles draw with
        // (dynamic resolution as the preset says, else as given).
        if let Ok(v) = std::env::var("TRINO_EDITOR_QUALITY") {
            let (preset, mode) = v.split_once(',').unwrap_or((v.as_str(), ""));
            if let Some(p) = trino_core::QualityPreset::parse(preset)
                .filter(|p| *p != trino_core::QualityPreset::Custom)
            {
                game_view.quality = p;
                game_view.dynres = match mode {
                    "dynres" => true,
                    "fixed" => false,
                    _ => trino_core::QualitySettings::preset(p)
                        .dynamic_resolution
                        .is_some(),
                };
            }
        }
        // Dev hook: TRINO_EDITOR_STEREO=<view>[:slider] (anaglyph,
        // side-by-side, left, right, flip): the Game view's stereo preview
        // on the 3DS (issue #63).
        if let Some((view, slider)) = std::env::var("TRINO_EDITOR_STEREO")
            .ok()
            .and_then(|v| trino_platform_pc::StereoView::parse_with_slider(&v))
        {
            game_view.stereo_view = view;
            game_view.stereo_slider = slider;
        }
        // Dev hook: TRINO_EDITOR_AO=game|on|off|mask, the Scene view's
        // ambient occlusion mode.
        if let Some(view) = std::env::var("TRINO_EDITOR_AO")
            .ok()
            .and_then(|v| trino_platform_pc::AoView::parse(&v))
        {
            scene_view.ao_view = view;
        }
        // Dev hook: TRINO_EDITOR_POST=game|on|off|bloom, the Scene view's
        // post-processing mode (issue #64).
        if let Some(view) = std::env::var("TRINO_EDITOR_POST")
            .ok()
            .and_then(|v| trino_platform_pc::PostView::parse(&v))
        {
            scene_view.post_view = view;
        }
        // Dev hook: TRINO_EDITOR_SHADOWS=tier|off|debug, the Scene view's
        // shadow mode (ADR 0025).
        if let Some(view) = std::env::var("TRINO_EDITOR_SHADOWS")
            .ok()
            .and_then(|v| trino_platform_pc::ShadowView::parse(&v))
        {
            scene_view.shadow_view = view;
        }
        // Dev hook: TRINO_EDITOR_VIEW=<view>[:near,far], what both views show
        // of the surfaces (issue #362).
        if let Some(view) = crate::viewport::SurfaceView::from_env() {
            (scene_view.surface, game_view.surface) = (view, view);
        }
        let cam = doc.scene.environment.core_camera();
        scene_view.cam.look_from(cam.eye, cam.target);
        // Dev hook: TRINO_EDITOR_SCENE_EYE=x,y,z puts the Scene view's eye
        // there, looking at the game camera's target (screenshots of what
        // sits by the game camera: its convergence plane, issue #63).
        if let Some(eye) = std::env::var("TRINO_EDITOR_SCENE_EYE").ok().and_then(|v| {
            let p: Vec<f32> = v.split(',').filter_map(|t| t.trim().parse().ok()).collect();
            (p.len() == 3).then(|| trino_core::Vec3::new(p[0], p[1], p[2]))
        }) {
            scene_view.cam.look_from(eye, cam.target);
        }
        let kept_choice = ViewChoice::load(&project.root);
        scene_view.choice = kept_choice;
        let thumbs = Thumbnailer::new(
            wgpu::Device::clone(&render_state.device),
            wgpu::Queue::clone(&render_state.queue),
        );

        // The watchers' threads wake the window: an idle one draws no frame
        // until it gets input, and would show a changed file only then.
        // Asset pipeline watcher: masters → rebake → changed handles.
        let (tx, asset_events) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        let watcher = pipeline::watch::watch_project(
            project.assets_dir(),
            pipeline::Platform::Pc,
            project.baked_dir(),
            &[],
            move |changed| {
                let _ = tx.send(changed);
                wake.request_repaint();
            },
        )
        .expect("failed to start asset watcher");

        // Text sources: scenes, prefabs, materials, the platformer level.
        let (ftx, file_events) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        let mut file_watcher =
            crate::text_watch::watch(std::time::Duration::from_millis(200), move |paths| {
                let _ = ftx.send(paths);
                wake.request_repaint();
            })
            .expect("failed to start file watcher");
        use notify_debouncer_full::notify::{RecursiveMode, Watcher as _};
        // The project mix (`assets/audio.toml`): the assets folder itself,
        // not its subfolders (the pipeline watcher has those).
        let mut watched = crate::scenes::Watched::default();
        if let Err(e) = file_watcher.watch(&project.assets_dir(), RecursiveMode::NonRecursive) {
            log.warn(format!("cannot watch the assets folder: {e}"));
        }
        watched.folders.push(project.assets_dir());
        for dir in [
            "scenes",
            "prefabs",
            "ui",
            "stories",
            "assets/materials",
            "assets/impostors",
            "assets/shared/particles",
            "assets/trims",
            "assets/surfaces",
            "examples/platformer/src",
        ] {
            // (`scenes::folder_to_watch` reads `watched`: a folder inside
            // one of these is never watched a second time.)
            // The editor's own content folders are created on first use;
            // the platformer level is the engine's, watched only where it
            // exists (a game project has none, and gets no stray folder).
            let kept = dir == "assets/trims" || dir == "assets/surfaces";
            if (dir.starts_with("examples/") || dir == "stories" || kept)
                && !Path::new(dir).is_dir()
            {
                continue;
            }
            let _ = std::fs::create_dir_all(dir);
            if let Err(e) = file_watcher.watch(Path::new(dir), RecursiveMode::Recursive) {
                log.warn(format!("cannot watch {dir}: {e}"));
            }
            watched.trees.push(PathBuf::from(dir));
        }
        // The Story tab's check reads the manifest and the consoles' own
        // masters, whose edits change no PC byte (so no rebake tells).
        if Path::new("stories").is_dir() {
            for (dir, deep) in STORY_SOURCES {
                let dir = Path::new(dir);
                let mode = if deep {
                    RecursiveMode::Recursive
                } else {
                    RecursiveMode::NonRecursive
                };
                if dir.is_dir()
                    && let Err(e) = file_watcher.watch(dir, mode)
                {
                    log.warn(format!("cannot watch {}: {e}", dir.display()));
                }
            }
        }
        // What the scene's products read beside these (issue #381). The
        // project's own folder tells when one of them is made.
        crate::products::follow_folders(Path::new(""), &mut watched, &mut |dir| {
            file_watcher
                .watch(dir, RecursiveMode::Recursive)
                .inspect_err(|e| log.warn(format!("cannot watch {}: {e}", dir.display())))
                .is_ok()
        });
        if let Err(e) = file_watcher.watch(Path::new("."), RecursiveMode::NonRecursive) {
            log.warn(format!("cannot watch the project's folder: {e}"));
        }
        watched.folders.push(PathBuf::new());
        // trino.toml (the Project tab's Packaging page, issue #61).
        let toml = Path::new("trino.toml");
        if toml.is_file()
            && let Err(e) = file_watcher.watch(toml, RecursiveMode::NonRecursive)
        {
            log.warn(format!("cannot watch {}: {e}", toml.display()));
        }
        // The UI's string tables, where the project has them.
        let i18n = Path::new("assets/i18n");
        if i18n.is_dir() {
            if let Err(e) = file_watcher.watch(i18n, RecursiveMode::NonRecursive) {
                log.warn(format!("cannot watch {}: {e}", i18n.display()));
            }
            watched.folders.push(i18n.to_path_buf());
        }

        let screenshot = screenshot_from_env();
        // Dev hook: TRINO_EDITOR_LANG=<tag> previews that language.
        let localization = crate::localization::Localization::from_env(&root);

        App {
            project,
            lib: Noted::new(lib),
            ground,
            doc,
            parked: None,
            parked_cam: None,
            #[cfg(test)]
            demo: None,
            scene_picker: None,
            scene_cams: Default::default(),
            kept_choice,
            close_project: false,
            closing: None,
            leaving: Default::default(),
            close_confirmed: false,
            window_title: String::new(),
            project_name: project_name(&root),
            show_unity: false,
            // A person's start looks for an update in the background; a
            // scripted one (hooks, tests) never touches the network.
            update: crate::update::Updater::new(crate::scenes::interactive()),
            dialog_error: None,
            dialog_of: None,
            asset_sel: None,
            resolved: Resolved::default(),
            resolved_game: Resolved::default(),
            away: Default::default(),
            scene_view: Box::new(scene_view),
            game_view: Box::new(game_view),
            thumbs,
            wanted: Default::default(),
            material_thumbs: Default::default(),
            prefab_thumbs: Default::default(),
            pending_materials: HashSet::new(),
            pending_proxies: Default::default(),
            thumb_rev: 0,
            log,
            cmds,
            dialog: None,
            collapsed: Noted::new(HashSet::new()),
            expanded: Noted::new(HashSet::new()),
            outline: Default::default(),
            census: Default::default(),
            renaming: None,
            naming: None,
            name_field: None,
            leave_name: false,
            followed: None,
            parts: Default::default(),
            hierarchy_filter: String::new(),
            hierarchy_filter_doc: PathBuf::new(),
            hierarchy_revealed: None,
            assets_tab,
            assets_filter: String::new(),
            assets_folders: HashMap::new(),
            assets_listing: Default::default(),
            groups: crate::groups::Groups::new(asset_group),
            maps_of: (0, 0),
            level: LevelEditor::load(PathBuf::from(LEVEL_PATH)),
            animate: true,
            effects: true,
            anim_start: Instant::now(),
            #[cfg(test)]
            clip_time: None,
            rev: 0,
            scene_rev: 0,
            seen: (0, 0),
            kept: Kept::default(),
            kept_game: Kept::default(),
            names: Default::default(),
            game_is_pc: false,
            game_behind: true,
            index: Index::default(),
            index_game: Index::default(),
            #[cfg(test)]
            tally: Tally::default(),
            play: None,
            play_choice: PlayChoice::load(Path::new("")),
            play_link: None,
            play_waits: None,
            after_save: crate::after_save::AfterSave::new(),
            closing_waits: false,
            has_game: has_game(Path::new("")),
            ships: crate::budget::Ships::of(Path::new("")),
            game_cmd: None,
            export: None,
            asset_events,
            sources_rev: 0,
            products_rev: 0,
            product_sources: Default::default(),
            _asset_watcher: Box::new(watcher),
            file_events,
            watch_folder: Box::new(move |dir: &Path, recursive: bool| {
                // (The project's root is the working directory.)
                let dir = if dir.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    dir
                };
                let mode = match recursive {
                    true => RecursiveMode::Recursive,
                    false => RecursiveMode::NonRecursive,
                };
                file_watcher.watch(dir, mode).is_ok()
            }),
            watched,
            written: Default::default(),
            painted: Default::default(),
            unsaved_paint: Default::default(),
            painted_of: None,
            pasting: None,
            watch: Default::default(),
            frames: 0,
            smoke_frames: std::env::var("TRINO_EDITOR_SMOKE_FRAMES")
                .ok()
                .and_then(|v| v.parse().ok()),
            screenshot,
            screenshot_requested: false,
            last_frame: Instant::now(),
            fps: 0.0,
            show_shortcuts: false,
            // Built on the first frame, when the window size is known.
            dock: None,
            // `TRINO_EDITOR_TAB=mixer|quality|memory|ui` brings that tab to
            // front, as `TRINO_EDITOR_UI` does the UI tab.
            focus_tab: match std::env::var("TRINO_EDITOR_TAB").as_deref() {
                Ok("mixer") => Some(Tab::Mixer),
                Ok("quality") => Some(Tab::Quality),
                Ok("memory") => Some(Tab::Memory),
                Ok("ui") => Some(Tab::Ui),
                Ok("accessibility") => Some(Tab::Accessibility),
                Ok("localization") => Some(Tab::Localization),
                Ok("project") => Some(Tab::Project),
                Ok("profiler") => Some(Tab::Profiler),
                Ok("net") => Some(Tab::Net),
                Ok("saves") => Some(Tab::Saves),
                Ok("story") => Some(Tab::Story),
                Ok("kit") => Some(Tab::Kit),
                _ if std::env::var_os("TRINO_EDITOR_UI").is_some() => Some(Tab::Ui),
                _ if std::env::var_os("TRINO_EDITOR_TRACE").is_some() => Some(Tab::Profiler),
                _ => None,
            },
            open_docs: Vec::new(),
            problems: Default::default(),
            autosave,
            left,
            // Dev hook: TRINO_EDITOR_PALETTE=<query> opens the palette.
            palette: std::env::var("TRINO_EDITOR_PALETTE").ok(),
            play_here_on_start: matches!(
                std::env::var("TRINO_EDITOR_PLAY").as_deref(),
                Ok("here" | "record")
            ) || std::env::var_os("TRINO_EDITOR_REPLAY").is_some(),
            simulate_controller: std::env::var("TRINO_EDITOR_PHYSICS").as_deref() == Ok("sim"),
            doors: crate::interior::DoorPreview {
                all: std::env::var("TRINO_EDITOR_DOORS").is_ok_and(|v| v == "open"),
                ..Default::default()
            },
            physics_cells: std::env::var("TRINO_EDITOR_PHYSICS_CELLS")
                .ok()
                .and_then(|v| match v.strip_prefix("0b") {
                    Some(b) => u64::from_str_radix(b, 2).ok(),
                    None => v.parse().ok(),
                })
                .unwrap_or(u64::MAX),
            graph_play: {
                let mut g = trino_asset_pipeline::anim_graph::GraphPlayback::new(&root);
                g.carry = false;
                g
            },
            graph_clock: 0.0,
            ripple_hook: std::env::var_os("TRINO_EDITOR_RIPPLE").is_some(),
            inspect_focus: std::env::var("TRINO_EDITOR_INSPECT").ok(),
            scroll_to_budget: false,
            // Dev hook: TRINO_EDITOR_LOD_PREVIEW=<m> previews the selected
            // entity's LOD at that distance.
            lod_preview: std::env::var("TRINO_EDITOR_LOD_PREVIEW")
                .ok()
                .and_then(|v| v.parse().ok())
                .zip(doc_selected)
                .map(|(d, p)| (p, d)),
            impostor_defs: load_impostor_defs(&root.join("assets")),
            impostor_thumbs: Default::default(),
            palette_pictures: Default::default(),
            palette_edit: None,
            anim: crate::anim_panel::AnimPanel::from_env(),
            anim_area: None,
            graph_gen: 0,
            graph_undone: false,
            closing_tab: None,
            budgets: None,
            ripples: trino_core::RippleBuffer::new(),
            ripple_tick: Instant::now(),
            console_models: (u64::MAX, Default::default()),
            texel: Default::default(),
            budget_job: Default::default(),
            manifest_kept: None,
            products: Default::default(),
            particles: Noted::new(pipeline::particles::load_all(&root.join("assets"))),
            pending_particles: HashSet::new(),
            material_preview: Default::default(),
            // `TRINO_EDITOR_OPEN=particles:<name>@n64` previews that platform.
            particles_view: crate::panels::particles::ParticlesView {
                platform: match open.rsplit_once('@').map(|(_, p)| p) {
                    Some("n64") => pipeline::Platform::N64,
                    Some("3ds") => pipeline::Platform::N3ds,
                    _ => pipeline::Platform::Pc,
                },
                ..Default::default()
            },
            // `TRINO_EDITOR_TEXTURE=<logical>@3ds,4`: that platform's
            // preview at 4×.
            textures: {
                let at = texture_hook.as_deref().and_then(|t| t.rsplit_once('@'));
                let (p, zoom) = at.map_or(("pc", None), |(_, a)| match a.split_once(',') {
                    Some((p, z)) => (p, z.parse().ok()),
                    None => (a, None),
                });
                let mut t = crate::textures::Textures::new(match p {
                    "n64" => 1,
                    "3ds" => 2,
                    "web" => 3,
                    _ => 0,
                });
                t.zoom = zoom.unwrap_or(1.0f32).clamp(1.0, 8.0);
                t
            },
            // `TRINO_EDITOR_OPEN=audio:<logical>@n64` overlays the N64.
            audio: crate::audio::AudioView::new(
                match open.strip_prefix("audio:").and_then(|o| o.rsplit_once('@')) {
                    Some((_, "n64")) => 1,
                    Some((_, "3ds")) => 2,
                    Some((_, "web")) => 3,
                    _ => 0,
                },
            ),
            mixer: crate::audio::MixState::load(&root.join("assets")),
            quality: crate::quality::QualityState::load(&root),
            access: crate::access::AccessState::load(&root),
            shipping: crate::shipping::ShippingState::load(&root),
            profiler: crate::profiler::ProfilerState::new(&root),
            net: crate::net::NetPanel::new(&root),
            kit: Default::default(),
            saves: Default::default(),
            shipping_preview: None,
            // Dev hook: TRINO_EDITOR_UI=<screen>[,<platform>[,<lang>[,<node
            // id>]]] opens the UI tab on that screen.
            story: {
                let mut s = crate::story_view::StoryView::load(&root);
                // TRINO_EDITOR_LANG: the editor-wide preview language.
                s.lang = localization.preview.clone().unwrap_or_default();
                Box::new(s)
            },
            ui_screens: {
                let mut s = crate::ui_screens::UiScreens::from_env(&root);
                // TRINO_EDITOR_LANG: the editor-wide preview language.
                if s.lang.is_none() {
                    s.lang = localization.preview.clone();
                }
                s
            },
            localization,
            render_state,
        }
    }

    pub fn time(&self) -> f32 {
        #[cfg(test)]
        if let Some(at) = self.clip_time {
            return at;
        }
        self.anim_start.elapsed().as_secs_f32()
    }

    pub fn view_input(&self) -> ViewInput<'_> {
        ViewInput {
            scene: &self.doc.scene,
            kept: &self.doc.unwritten,
            resolved: &self.resolved,
            products: self.products[0].overlay(),
            project: &self.project,
            selected: self.doc.sel.active().map(Vec::as_slice),
            extra: self.doc.sel.others(),
            index: &self.index,
            rev: self.rev,
            scene_rev: self.scene_rev,
            content: self.kept.content(),
            doors: &self.doors,
            animate: self.animate,
            lod_preview: self.lod_preview.as_ref().map(|(p, d)| (p.as_slice(), *d)),
            budgets: self.budgets.as_ref().map(|b| &b.1),
            tmem: Some(&self.project.tmem),
            water: (self.water_time(), self.ripples.as_slice()),
            audio: self.audio.totals.as_ref().map(|(_, t)| t),
            quality: Some(&self.quality.table),
            memory: (self.groups.ready_plans())
                .map(|p| (p, self.doc.groups_with(&self.census.1.groups))),
            stereo_preview: self.game_view.stereo_view != trino_platform_pc::StereoView::Off,
            ships: self.ships,
            scene_path: &self.doc.path,
            physics_cells: self.physics_cells,
            props_schema: self.lib.props_schema.as_ref(),
            prefab: self.doc.is_prefab(),
            variant: self.doc.is_variant(),
            open_at: self.opened_at(),
            sel_rev: self.doc.sel.rev(),
            posed: self.kept.plays(&self.resolved),
            lib: &self.lib,
            particles: &self.particles,
            effects: self.effects,
            access: self.access.view(),
            kit: None,
            captions: Some((
                &self.access.caption,
                &self.localization.langs,
                self.localization.preview.as_deref(),
            )),
        }
    }

    /// The water clock of the views: the preview clock while animations
    /// play, frozen at 0 otherwise.
    pub fn water_time(&self) -> f32 {
        if self.animate { self.time() } else { 0.0 }
    }

    /// Drop a ripple on the water surface at entity `path`, as a game would
    /// where something falls in: on its triangle nearest where the scene's
    /// camera looks, so the Game view shows it (the middle of a curved
    /// river's bounds is on the bank).
    pub fn drop_ripple(&mut self, path: &[usize]) {
        let Some(item) = self.resolved.items.iter().find(|i| i.owner == path) else {
            return;
        };
        let Some((id, _)) = item.model.as_ref() else {
            return;
        };
        let look = self.doc.scene.environment.core_camera().target;
        let at = self
            .project
            .model_by_id(*id)
            .and_then(|m| ripple_point(&m.tmdl, &item.matrix, look))
            .unwrap_or_else(|| {
                let p = item.matrix.transform_point(trino_core::Vec3::ZERO);
                trino_core::Vec2::new(p.x, p.z)
            });
        self.ripples.spawn(at, 0.12);
    }

    /// What the panels show of the whole scene, as it is.
    pub fn census(&mut self) -> std::sync::Arc<Census> {
        self.doc.sync();
        let of = self.doc.tree_rev();
        if self.census.0 != of {
            self.census = (of, std::sync::Arc::new(Census::of(&self.doc.scene)));
        }
        self.census.1.clone()
    }

    /// The maps the manifest gives the models (`[models.x] maps`) follow its
    /// text and the models. (A line changed there may bake no other byte.)
    fn follow_maps(&mut self) {
        let of = (self.groups.rev(), self.project.generation);
        if std::mem::replace(&mut self.maps_of, of) == of {
            return;
        }
        let manifest = self.groups.manifest.as_ref();
        let maps = manifest.map(|m| self.project.model_maps(m));
        if let Some(maps) = maps.filter(|m| *m != self.lib.model_maps) {
            self.lib.model_maps = maps;
        }
        // And the surface palettes the manifest bakes them with.
        let palettes = manifest.map(|m| {
            let named = m
                .models
                .iter()
                .filter_map(|(name, decl)| Some((format!("models/{name}"), decl.palette.clone()?)));
            named.collect()
        });
        if let Some(palettes) = palettes.filter(|p| *p != self.lib.model_palettes) {
            self.lib.model_palettes = palettes;
        }
    }

    /// What is made from the scene depends on: the document, the library and
    /// the baked assets.
    pub fn content(&self) -> crate::kept::Content {
        (self.doc.rev(), self.lib.rev(), self.project.generation)
    }

    /// Bring what the Game view shows up to the scene; `work` is what brought
    /// `resolved` there since the last time.
    fn follow_game(&mut self, mut work: Work) {
        if std::mem::take(&mut self.game_behind) {
            work = Work::All;
        }
        let graphs = self.index.has(index::GRAPH);
        match self.game_view.target() {
            trino_scene::Target::Pc => {
                if !std::mem::replace(&mut self.game_is_pc, true) {
                    work = Work::All;
                    self.kept_game.forget();
                }
                let out = &mut self.resolved_game;
                self.kept.copy(&self.resolved, out, &work);
                #[cfg(test)]
                if out.items.len() <= crate::kept::CHECKED {
                    assert!(*out == self.resolved, "stale after {work:?}");
                }
            }
            t => {
                self.game_is_pc = false;
                // (Edits of this frame included, when a tab asks for it.)
                self.doc.sync();
                let (content, time) = (self.content(), self.time());
                let (from, out) = ((&self.doc, &*self.lib), &mut self.resolved_game);
                let work = self.kept_game.refresh(out, content, from, time, t);
                let models = |id| self.project.bounds_of(id);
                self.index_game.follow(&work, out, &self.doc.scene, &models);
                if graphs {
                    self.graph_play.apply(&mut out.items);
                }
            }
        }
    }

    /// Bring `resolved` up to the scene as it is, edits of this frame
    /// included.
    pub(crate) fn resolve_now(&mut self) {
        let work = self.resolve_kept();
        if self.game_is_pc && !self.game_behind {
            let to = &mut self.resolved_game;
            self.kept.copy(&self.resolved, to, &work);
        }
    }

    fn resolve_kept(&mut self) -> Work {
        // (With instances open it is as they were opened, and named for it.)
        if self.doc.scene.is_open() {
            return Work::Clocks;
        }
        self.doc.sync();
        let (content, time) = (self.content(), self.time());
        let from = (&self.doc, &*self.lib);
        let pc = trino_scene::Target::Pc;
        let out = &mut self.resolved;
        let work = self.kept.refresh(out, content, from, time, pc);
        self.away.refresh(content, from);
        if work == Work::All {
            // (A part resolved again has the names and the blocks it had.)
            self.names = Default::default();
        }
        let models = |id| self.project.bounds_of(id);
        self.index.follow(&work, out, &self.doc.scene, &models);
        #[cfg(test)]
        {
            self.tally.resolved += work.items(out);
        }
        work
    }

    /// The scene's frame on the N64, the 3DS, the PC native profile, the
    /// Web and the consoles' expanded tiers from its camera
    /// (`trino_scene::budget`, what `cargo xtask scene budget` prints), in
    /// `budget::BUDGET_TARGETS` order: the PC bakes of the models, except
    /// where a console has its own.
    pub fn platform_budgets(&self) -> crate::budget::Budgets {
        let consoles = &self.console_models.1;
        let manifest = self.budget_manifest();
        let decals = manifest
            .as_deref()
            .map(|m| (m, self.project.root.as_path()));
        crate::budget::budgets_of(&self.doc.scene, &self.lib, decals, &|t, id| match consoles
            .get(&(t, id.0))
        {
            Some(own) => own.as_deref(),
            None => self.project.model_by_id(id).map(|m| m.tmdl.as_slice()),
        })
    }

    /// The manifest the budgets cut decals with: kept while the assets are
    /// the same, read again otherwise.
    fn budget_manifest(&self) -> Option<std::sync::Arc<pipeline::Manifest>> {
        let of = (self.project.generation, self.sources_rev);
        match &self.manifest_kept {
            Some((kept, manifest)) if *kept == of => manifest.clone(),
            _ => pipeline::Manifest::load(&self.project.manifest_path())
                .ok()
                .map(std::sync::Arc::new),
        }
    }

    /// A mark whose texture is in a group the scene does not load would draw
    /// white in the game (issue #373): the scene requires its group, in the
    /// step of what put the mark there. A prefab has no `requires`.
    fn require_textures(&mut self, material: &str) {
        if matches!(self.doc.kind, DocKind::Prefab { .. }) {
            return;
        }
        let Some(manifest) = self.budget_manifest() else {
            return;
        };
        let Some(def) = self.lib.materials.get(material) else {
            return;
        };
        let known = manifest.logicals();
        let mut loaded = self.doc.whole().requires.clone();
        for (_, path) in def.sprites() {
            if !known.iter().any(|k| k == path) || manifest.in_boot(path) {
                continue;
            }
            let groups = manifest.groups_of(path);
            if groups.iter().any(|g| loaded.contains(g)) {
                continue;
            }
            if let Some(group) = groups.into_iter().next() {
                self.log.info(format!(
                    "the scene now requires the group `{group}`, for {path}"
                ));
                loaded.push(group.clone());
                self.doc.scene.requires.push(group);
            }
        }
    }

    /// The budgets' manifest is of the assets as they are.
    #[cfg(test)]
    pub fn manifest_is_current(&self) -> bool {
        let of = (self.project.generation, self.sources_rev);
        self.manifest_kept.as_ref().is_some_and(|(k, _)| *k == of)
    }

    /// A master of the assets changed, as the watcher counts it.
    #[cfg(test)]
    pub fn sources_changed(&mut self) {
        self.sources_rev += 1;
    }

    /// What the Scene view draws of the products, for tests.
    #[cfg(test)]
    pub fn scene_overlay(&self) -> Option<&crate::products::Overlay> {
        self.products[0].overlay()
    }

    /// A file the products read beside the scene changed, as a paint file
    /// written does.
    #[cfg(test)]
    pub fn side_files_changed(&mut self) {
        self.products_rev += 1;
    }

    /// The budgets are the scene's as it is, and no thread works on more.
    #[cfg(test)]
    pub fn all_made(&self, unasked: bool) -> bool {
        let of = self.budgets.as_ref().map(|b| b.0);
        of == Some(self.budget_key()) && self.budget_job.idle() && (unasked || self.groups.idle())
    }

    /// The products (issue #381) `kind`'s view draws, made for what it shows.
    pub(crate) fn keep_products(&mut self, ctx: &egui::Context, kind: ViewKind) {
        let (i, target, content) = match kind {
            ViewKind::Scene => (0, trino_scene::Target::Pc, self.kept.content()),
            ViewKind::Game => {
                let kept = match self.game_is_pc {
                    true => &self.kept,
                    false => &self.kept_game,
                };
                (1, self.game_view.target(), kept.content())
            }
        };
        // A paint folder made while the editor is open (`xtask paint`, an
        // agent) is followed from the scene that names it.
        if self.painted_of != Some(content) {
            self.painted_of = Some(content);
            let paints: Vec<PathBuf> = (self.resolved.items.iter())
                .filter_map(|i| i.art.as_ref())
                .flat_map(|art| {
                    use crate::tools::brush::PaintKind;
                    let masks = art.paint.as_ref().map(|p| PaintKind::Mask.file(p));
                    let plants = art.foliage.as_ref().and_then(|f| f.paint.as_ref());
                    [masks, plants.map(|p| PaintKind::Plants.file(p))]
                })
                .flatten()
                .map(PathBuf::from)
                .collect();
            for file in paints {
                self.follow_folder(&file);
            }
        }
        let resolved = match kind {
            ViewKind::Scene => &self.resolved,
            ViewKind::Game => &self.resolved_game,
        };
        let (project, lib, doc) = (&self.project, &self.lib, &self.doc);
        let sources = &mut self.product_sources;
        let assets = (project.generation, self.sources_rev);
        let rev = self.products_rev;
        let said = self.products[i].frame(ctx, doc.id(), content, rev, resolved, target, || {
            products_work(project, lib, doc, (sources, assets), target)
        });
        for problem in said {
            self.log
                .warn(format!("scene products ({}): {problem}", target.key()));
        }
    }

    /// What the budgets are made of: the content, and the files beside the
    /// scene the products read (a paint file written changes nothing else).
    /// (Both only grow, so their sum names one state.)
    pub fn budget_key(&self) -> crate::kept::Content {
        let (doc, lib, assets) = self.content();
        (doc, lib, assets.wrapping_add(self.products_rev))
    }

    /// `budgets` for the scene as it is, or on their way for a large one.
    fn keep_budgets(&mut self, ctx: &egui::Context) {
        // (Before the small scenes' way out: going back to a large one from a
        // small one is another document as well.)
        if self.budget_job.turn_to(self.doc.id()) {
            self.budgets = None;
        }
        let content = self.budget_key();
        let mut have = self.budgets.as_ref().map(|b| b.0);
        // The manifest is read once per state of the assets, and budgets made
        // with the one before are made again.
        let of = (self.project.generation, self.sources_rev);
        if self.manifest_kept.as_ref().is_none_or(|(k, _)| *k != of) {
            let manifest = self.budget_manifest();
            self.manifest_kept = Some((of, manifest));
            self.budget_job.drop_running();
            have = None;
            if let Some(budgets) = &mut self.budgets {
                budgets.0 = (u64::MAX, u64::MAX, u64::MAX);
            }
        }
        // A scene with decals or paint makes each platform's meshes: never in
        // the frame a projector is dragged in.
        let items = &self.resolved.items;
        let in_frame =
            items.len() <= crate::later::IN_FRAME && !crate::budget::makes_products(items);
        if in_frame {
            if have != Some(content) {
                #[cfg(test)]
                {
                    self.tally.budgets += 1;
                }
                self.budgets = Some((content, self.platform_budgets()));
            }
            return;
        }
        let (manifest, root) = (self.budget_manifest(), self.project.root.clone());
        let made = self.budget_job.frame(ctx, content, have, || {
            let (scene, lib) = (self.doc.scene.clone(), self.lib.shared());
            let consoles = self.console_models.1.clone();
            let models = self.project.models.values();
            let models: std::collections::HashMap<u32, std::sync::Arc<Vec<u8>>> =
                models.map(|m| (m.id, m.tmdl.clone())).collect();
            move || {
                let decals = manifest.as_deref().map(|m| (m, root.as_path()));
                crate::budget::budgets_of(&scene, &lib, decals, &|t, id| match consoles
                    .get(&(t, id.0))
                {
                    Some(own) => own.as_deref(),
                    None => models.get(&id.0).map(|m| m.as_slice()),
                })
            }
        });
        if made.is_some() {
            self.budgets = made;
        }
    }

    // ------------------------------------------------------------ files --

    /// Set a packaging key of `trino.toml` (what `cargo xtask package
    /// config set` does) and read the file back.
    pub fn write_ship_key(&mut self, key: &str, value: &str) -> Result<(), String> {
        let path = trino_asset_pipeline::ship::path(&self.project.root);
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let out = trino_asset_pipeline::ship::set(&text, key, value)?;
        self.write_echo(path, out)?;
        self.project_settings_changed();
        Ok(())
    }

    /// Run `cargo xtask <args> --project <this project>` in the background
    /// (its output in the terminal the editor started from; the Project
    /// tab shows the result line).
    pub fn run_xtask_job(&mut self, args: &[&str], what: &'static str) {
        if self.shipping.job.is_some() {
            return;
        }
        let engine = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let mut all: Vec<String> = vec![
            "run".into(),
            "--manifest-path".into(),
            engine.join("Cargo.toml").display().to_string(),
            "-p".into(),
            "xtask".into(),
            "--".into(),
        ];
        all.extend(args.iter().map(|a| a.to_string()));
        if self.project.root.join("trino.toml").is_file() {
            all.extend(["--project".into(), self.project.root.display().to_string()]);
        }
        self.log.info(format!("$ cargo {}", all.join(" ")));
        match Command::new(cargo).args(&all).spawn() {
            Ok(child) => self.shipping.job = Some((child, what)),
            Err(e) => self.log.toast(Level::Error, format!("{what} failed: {e}")),
        }
    }

    /// Bake every asset again and reload them all (a Console entry's
    /// Re-bake): a damaged baked file is rewritten from its master.
    /// Open every row above `path` in the Hierarchy, so its own row is
    /// drawn. (A prefab instance starts closed and opens through
    /// `expanded`; any other group starts open and closes through
    /// `collapsed`.)
    pub(crate) fn open_ancestors(&mut self, path: &[usize]) {
        let file = crate::panels::hierarchy::file_row(self.doc.whose(path));
        self.collapsed.remove(&file);
        for depth in 1..path.len() {
            let above = &path[..depth];
            let instance = self
                .doc
                .scene
                .get(above)
                .is_some_and(|e| e.prefab.is_some());
            // (Only when it is not: the rows are made again.)
            if instance && !self.expanded.contains(above) {
                self.expanded.insert(above.to_vec());
            } else if !instance && self.collapsed.contains(above) {
                self.collapsed.remove(above);
            }
        }
    }

    /// The manifest was written: its `lods` may ask for other levels of detail
    /// (or none) than the project holds (`Project::follow_lods`).
    fn follow_lods(&mut self) {
        if self.project.follow_lods() {
            self.lib.model_lods = self.project.model_lods();
            self.follow_own_lods();
        }
    }

    /// The levels of the platforms with masters of their own, for everything
    /// that resolves a scene for one: the budgets, the Game view.
    fn follow_own_lods(&mut self) {
        let own = self.console_models.1.own_lods(&self.project);
        // (Writing to it is news to all that is made from the library.)
        if own != self.lib.own_lods {
            self.lib.own_lods = own;
        }
    }

    pub(crate) fn rebake(&mut self, logical: &str) {
        self.log.info(format!("re-baking (asked for {logical})"));
        let mut failed = false;
        for line in self.project.bake_and_load() {
            match line {
                Ok(l) => self.log.info(l),
                Err(e) => {
                    failed = true;
                    self.log.error(e);
                }
            }
        }
        let all: Vec<String> = self
            .project
            .sprites
            .keys()
            .chain(self.project.models.keys())
            .cloned()
            .collect();
        self.scene_view.upload(&self.project, &all);
        self.game_view.upload(&self.project, &all);
        self.lib.model_bounds = self.project.model_bounds();
        self.lib.collision = self.ground.meshes(&self.project.assets_dir());
        self.lib.model_submeshes = self.project.model_submeshes();
        self.lib.model_lods = self.project.model_lods();
        if failed {
            // (The reason is the Console's last error: a missing master, a
            // manifest that does not parse.)
            self.log
                .toast(Level::Error, "the bake failed: see the Console");
        } else if self
            .project
            .load_errors
            .iter()
            .any(|e| e.logical == logical)
        {
            self.log.toast(
                Level::Error,
                format!("{logical} is still damaged after a bake"),
            );
        } else {
            // (A Console entry's Re-bake names its asset; Reimport All
            // names the command.)
            let what = if logical == REIMPORT_ALL {
                "reimported every asset".to_string()
            } else {
                format!("re-baked {logical}")
            };
            self.log
                .toast(Level::Ok, format!("{} {what}", icon::ARROWS_CLOCKWISE));
        }
        log_load_errors(&mut self.log, &self.project);
    }

    pub(crate) fn write_echo(&mut self, path: PathBuf, text: String) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        replace_file(&path, &text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        self.written.insert(path, text);
        Ok(())
    }

    /// The session's snap steps become the project's.
    fn save_snap_steps(&mut self) {
        use crate::tools::snap::Steps;
        let steps = self.scene_view.tools.steps();
        let path = Steps::path(&self.project.root);
        match self.write_echo(path.clone(), steps.to_ron()) {
            Ok(()) => {
                let tools = &mut self.scene_view.tools;
                (tools.project, tools.session) = (steps, None);
                self.log.toast(
                    Level::Ok,
                    format!("Snap steps saved for the project: {}", path.display()),
                );
            }
            Err(e) => self.log.toast(Level::Error, e),
        }
    }

    /// Write a prefab over its file, keeping what the file says around what
    /// changed.
    fn save_prefab_file(&mut self, file: PathBuf, prefab: &Prefab) -> Result<(), String> {
        let disk = prefab_text(&file)?;
        if let Ok(there) = Prefab::from_ron(&disk) {
            let name = file.display().to_string();
            crate::doc::same_sort(&name, prefab.base.is_some(), &there)?;
        }
        let text = prefab.to_ron_over(&disk);
        self.write_echo(file.clone(), text.clone())?;
        self.after_save.saved(&file);
        self.warn_lost(&file, &trino_scene::lost_comments(&disk, &text));
        Ok(())
    }

    /// Give the prefab of the instance at `path` what the instance changes in
    /// it: `change`, or all. The prefab's file is written, every instance
    /// follows, and the two are one undo step (ADR 0103).
    fn apply_to_prefab(&mut self, path: &[usize], change: Option<&Change>) -> Result<(), String> {
        // (What was edited before it is a step of its own.)
        self.doc.commit(true);
        let entity = self.doc.scene.get(path).cloned();
        let instance = entity.as_ref().and_then(|e| e.prefab.as_ref());
        let of = instance.ok_or("not a prefab instance")?.path.clone();
        // (Asked first: once applied, the instance has none left.)
        let file = Library::prefab_file(Path::new(""), &of);
        let text = prefab_text(&file)?;
        // (The watcher may not have said so yet: the undo takes away the file
        // that this makes again.)
        let was = file.exists().then_some(text);
        let known = self.lib.prefabs.get(&of).cloned();
        let refs = self.doc.refs();
        let (lib, scene) = (&mut *self.lib, &mut self.doc.scene);
        let mut give = |scene: &mut Scene| match change {
            Some(change) => lib.apply_change_to_prefab(scene, path, change),
            None => lib.apply_overrides_to_prefab(scene, path),
        };
        let given = match refs {
            Refs::Prefab => trino_scene::prefab_as_scene(scene, give)?,
            Refs::Scene => give(scene)?,
        };
        let logical = given.prefab;
        let file = Library::prefab_file(Path::new(""), &logical);
        if let Err(e) = self.save_prefab_file(file.clone(), &given.content) {
            // The file does not have them: the instance does, still.
            if let (Some(was), Some(e)) = (entity, self.doc.scene.get_mut(path)) {
                *e = was;
            }
            if let Some(known) = known {
                self.lib.insert_prefab(logical, known);
            }
            return Err(e);
        }
        if was.is_none() {
            let gone = format!("{} was gone, and is written again", file.display());
            self.log.warn(gone);
        }
        let now = std::fs::read_to_string(&file).ok();
        self.doc
            .commit_with(crate::doc::Beside::Prefab(crate::doc::PrefabBeside {
                logical: logical.clone(),
                file,
                was,
                now,
                known: known.map(Box::new),
            }));
        for s in given.stale {
            self.log.warn(format!("dropped stale override `{s}`"));
        }
        for s in given.unfit {
            self.log.warn(format!("changed nothing in the prefab: {s}"));
        }
        for s in &given.kept {
            self.log.warn(format!("stays on the instance: {s}"));
        }
        for s in given.breaks {
            self.log
                .warn(format!("wrong from now on, by this change: {s}"));
        }
        let what = change.map_or("overrides".to_string(), Change::to_string);
        let mut said = format!("{} {what} applied to {logical}", icon::PACKAGE);
        said.push_str(match given.kept.is_empty() {
            false => ": what it has no place for stays on the instance",
            true => " — every instance follows",
        });
        self.log.toast(Level::Ok, said);
        Ok(())
    }

    /// The step just undone or redone wrote a prefab too: its file has the
    /// text from before again, if nothing else was written there since.
    fn turn_prefab(&mut self) {
        // (The step brought its own selection: the parts it names are those at
        // its paths.)
        self.parts.forget_names(self.doc.id());
        let beside = match self.doc.take_asked() {
            Some(crate::doc::Beside::Prefab(beside)) => beside,
            Some(crate::doc::Beside::Paint(files)) => return self.turn_paint(files),
            None => return,
        };
        let logical = beside.logical;
        let file = beside.file.clone();
        let removes = beside.was.is_none();
        let there = std::fs::read_to_string(&beside.file).ok();
        let done = if there != beside.now {
            Err("it changed since".to_string())
        } else {
            // The text goes back as it was, whether it opens or not, and a
            // file that was not there goes.
            let was = beside.was.as_deref();
            let was = was.and_then(|t| Prefab::from_ron(t).ok());
            let done = match beside.was {
                Some(text) => self.write_echo(beside.file, text),
                None => std::fs::remove_file(&beside.file)
                    .map_err(|e| format!("cannot remove {}: {e}", beside.file.display())),
            };
            done.map(|()| was.or(beside.known.map(|p| *p)))
        };
        match done {
            Ok(was) => {
                // (The command is given no file that is not there.)
                if !removes {
                    self.after_save.saved(&file);
                }
                if let Some(was) = was {
                    self.lib.insert_prefab(logical, was);
                }
            }
            Err(why) => self.log.toast(
                Level::Warn,
                format!("{logical} stays as it is, only the scene changed: {why}"),
            ),
        }
    }

    /// A brush stroke (issue #372): its files written and its entities named
    /// in the scene, as one step of undo.
    fn paint(&mut self, files: Vec<crate::tools::brush::PaintedFile>) {
        // An edit in flight is its own step.
        self.doc.commit(true);
        let mut written = Vec::new();
        let mut refused = false;
        for mut f in files {
            // (The scene is the one painted: a changed one drops the stroke.)
            f.owner_name = self.doc.scene.draw_name(&f.owner).unwrap_or_default();
            // Someone else (an agent, `paint fill`) may have written the file
            // since the press: what they wrote is not painted over.
            let file = f.kind.file(&f.path);
            if std::fs::read(self.project.root.join(&file)).ok() != f.was {
                let why = format!(
                    "{file} changed while you painted: your stroke on `{}` is not written; \
                     paint it again",
                    f.item
                );
                self.log.toast(Level::Warn, why);
                refused = true;
                continue;
            }
            let (owner, named) = match named_by(&self.doc.scene, &self.lib, &f) {
                Ok(found) => found,
                Err(e) => {
                    self.log.toast(Level::Error, e);
                    refused = true;
                    continue;
                }
            };
            if let Err(e) = self.write_paint(&file, Some(&f.now)) {
                let why = format!(
                    "{e}: your stroke on `{}` is not saved. It is kept, and Save tries again",
                    f.item
                );
                self.log.toast(Level::Error, why);
                // (It was painted over the one kept before, so it holds that
                // one too.)
                self.doc.unwritten.retain(|k| !k.same_instance(&f));
                self.doc.unwritten.push(f);
                refused = true;
                continue;
            }
            self.doc.unwritten.retain(|k| !k.same_instance(&f));
            if let Some(entity) = named
                && let Some(slot) = self.doc.scene.get_mut(&owner)
            {
                *slot = entity;
            }
            self.note_paint(&file, f.was.clone(), Some(f.now.clone()));
            written.push(crate::doc::PaintBeside {
                path: file,
                was: f.was,
                now: Some(f.now),
            });
        }
        if !written.is_empty() {
            self.doc.commit_beside(crate::doc::Beside::Paint(written));
        }
        if refused {
            // The view shows what the file has, not the stroke.
            self.scene_view.brush.forget();
            self.products_rev += 1;
        }
    }

    /// Write the strokes of the document at `path` that a write refused, each
    /// before its entity names it: a step of the document like a stroke. The
    /// first error of those that stay kept.
    fn write_kept_paint(&mut self, path: &Path) -> Option<String> {
        let doc = self.open_doc(path)?;
        if doc.unwritten.is_empty() {
            return None;
        }
        doc.commit(true);
        let kept = std::mem::take(&mut doc.unwritten);
        let (mut written, mut left, mut failed) = (Vec::new(), Vec::new(), None);
        for f in kept {
            let file = f.kind.file(&f.path);
            let there = std::fs::read(self.project.root.join(&file)).ok();
            // (Undone, or written by someone else since.)
            if there != f.was {
                let why = format!(
                    "{file} changed since: the stroke on `{}` that wasn't saved is dropped",
                    f.item
                );
                self.log.toast(Level::Warn, why);
                continue;
            }
            // (From the scene with the names given so far: parts of one
            // instance are named on one entity.)
            let (owner, entity) = match named_by(&self.doc_at(path)?.scene, &self.lib, &f) {
                Ok(found) => found,
                Err(e) => {
                    failed.get_or_insert(format!(
                        "{e}: the stroke that wasn't saved is kept. Undo that, or Revert to \
                         drop it"
                    ));
                    left.push(f);
                    continue;
                }
            };
            if let Err(e) = self.write_paint(&file, Some(&f.now)) {
                failed.get_or_insert(e);
                left.push(f);
                continue;
            }
            self.note_paint_of(path, &file, f.was.clone(), Some(f.now.clone()));
            if let Some(entity) = entity
                && let Some(slot) = self.open_doc(path)?.scene.get_mut(&owner)
            {
                *slot = entity;
            }
            written.push(crate::doc::PaintBeside {
                path: file,
                was: f.was,
                now: Some(f.now),
            });
        }
        let doc = self.open_doc(path)?;
        if !written.is_empty() {
            doc.commit_beside(crate::doc::Beside::Paint(written));
        }
        doc.unwritten = left;
        failed
    }

    /// The open document at `path`, to read.
    fn doc_at(&self, path: &Path) -> Option<&Doc> {
        let others = self.parked.iter().chain(&self.open_docs);
        std::iter::once(&self.doc)
            .chain(others)
            .find(|d| d.path == path)
    }

    /// The open document at `path`, in front or not.
    fn open_doc(&mut self, path: &Path) -> Option<&mut Doc> {
        let others = self.parked.iter_mut().chain(&mut self.open_docs);
        let mut open = std::iter::once(&mut self.doc).chain(others);
        open.find(|d| d.path == path)
    }

    /// An undone or redone stroke: its files as they were.
    fn turn_paint(&mut self, files: Vec<crate::doc::PaintBeside>) {
        self.scene_view.brush.forget();
        for f in files {
            let there = std::fs::read(self.project.root.join(&f.path)).ok();
            if there != f.now {
                let why = format!("{} changed since: it stays", f.path);
                self.log.toast(Level::Warn, why);
                continue;
            }
            match self.write_paint(&f.path, f.was.as_deref()) {
                Ok(()) => self.note_paint(&f.path, f.now, f.was),
                Err(e) => self.log.toast(Level::Error, e),
            }
        }
    }

    /// The document in front wrote a paint file: `before` is what its last
    /// save left there, unless it wrote the file already.
    fn note_paint(&mut self, path: &str, before: Option<Vec<u8>>, now: Option<Vec<u8>>) {
        let doc = self.doc.path.clone();
        self.note_paint_of(&doc, path, before, now);
    }

    /// [`note_paint`](Self::note_paint) for the document at `doc`.
    fn note_paint_of(
        &mut self,
        doc: &Path,
        path: &str,
        before: Option<Vec<u8>>,
        now: Option<Vec<u8>>,
    ) {
        let of = self.unsaved_paint.entry(doc.to_path_buf()).or_default();
        let entry = of.entry(path.to_string());
        entry.or_insert((before, None)).1 = now;
    }

    /// The paint files of the document at `doc` go back to what its last save
    /// left, each that still has what the editor wrote. The ones that moved.
    fn discard_paint(&mut self, doc: &Path) -> Vec<crate::doc::PaintBeside> {
        let mut moved = Vec::new();
        // What never got written goes too.
        if let Some(d) = self.open_doc(doc) {
            d.unwritten.clear();
        }
        let files = self.unsaved_paint.remove(doc).unwrap_or_default();
        for (path, (saved, ours)) in files {
            if saved == ours {
                continue;
            }
            let there = std::fs::read(self.project.root.join(&path)).ok();
            if there != ours {
                let why = format!("{path} changed since: it stays");
                self.log.toast(Level::Warn, why);
                continue;
            }
            match self.write_paint(&path, saved.as_deref()) {
                Ok(()) => moved.push(crate::doc::PaintBeside {
                    path,
                    was: ours,
                    now: saved,
                }),
                Err(e) => self.log.toast(Level::Error, e),
            }
        }
        if !moved.is_empty() {
            self.scene_view.brush.forget();
        }
        moved
    }

    /// Write (or take away) a paint file of the editor's own: the products
    /// follow it, and its watcher says nothing of it.
    fn write_paint(&mut self, file: &str, bytes: Option<&[u8]>) -> Result<(), String> {
        crate::tools::brush::write(&self.project.root, file, bytes)?;
        self.painted
            .insert(file.to_string(), bytes.map(<[u8]>::to_vec));
        self.follow_folder(Path::new(file));
        self.products_rev += 1;
        Ok(())
    }

    /// The logical path of a new prefab called `name`.
    fn new_prefab(&self, name: &str) -> Result<String, String> {
        if Named::of(name, "prefabs", self.lib.prefabs.keys()) != Named::Good {
            return Err(format!("`{name}` is not a valid prefab name"));
        }
        let logical = format!("prefabs/{name}");
        let file = Library::prefab_file(Path::new(""), &logical);
        if self.lib.prefabs.contains_key(&logical) || file.exists() {
            return Err(format!("{logical} already exists"));
        }
        Ok(logical)
    }

    fn make_variant(&mut self, of: VariantOf, name: &str) -> Result<(), String> {
        let logical = self.new_prefab(name)?;
        let mut undo = None;
        let (prefab, notes) = match of {
            VariantOf::Prefab(base) => {
                if let Some(why) = self.lib.broken(&base) {
                    return Err(format!("prefab `{base}`: {why}"));
                }
                (Prefab::variant(PrefabInstance::new(base)), Vec::new())
            }
            VariantOf::Instance(path) => {
                let refs = self.doc.refs();
                let (lib, scene) = (&mut *self.lib, &mut self.doc.scene);
                undo = scene.get(&path).cloned().map(|e| (path.clone(), e));
                let mut make = |scene: &mut Scene| lib.make_variant(scene, &path, &logical);
                let given = match refs {
                    Refs::Prefab => trino_scene::prefab_as_scene(scene, make)?,
                    Refs::Scene => make(scene)?,
                };
                let breaks = given.breaks.iter();
                let breaks = breaks.map(|b| format!("wrong from now on, by this change: {b}"));
                let missed = [given.stale, given.unfit, given.kept].concat();
                let missed = missed
                    .into_iter()
                    .map(|m| format!("not in the variant: {m}"));
                (given.content, missed.chain(breaks).collect())
            }
        };
        let file = Library::prefab_file(Path::new(""), &logical);
        if let Err(e) = self.write_echo(file.clone(), prefab.to_ron()) {
            self.lib.prefabs.remove(&logical);
            self.lib.derive_variants();
            if let Some((path, was)) = undo
                && let Some(e) = self.doc.scene.get_mut(&path)
            {
                *e = was;
            }
            return Err(e);
        }
        self.after_save.saved(&file);
        let base = prefab.base.as_ref().map_or("", |b| &b.path);
        let said = format!("{} created {logical}, a variant of {base}", icon::PACKAGE);
        self.log.toast(Level::Ok, said);
        for note in notes {
            self.log.warn(note);
        }
        self.lib.insert_prefab(logical.clone(), prefab);
        // (Made from Assets, it is what the Inspector shows.)
        if undo.is_none() {
            self.asset_sel = Some(AssetSel::Prefab(logical));
            self.doc.select_only(None);
        }
        Ok(())
    }

    /// Put instances of `logical` in `scene`, the document's or a copy of it.
    fn replace(
        &self,
        scene: &mut Scene,
        paths: &[Vec<usize>],
        logical: &str,
        keep: bool,
    ) -> Result<Vec<Replaced>, String> {
        if paths.is_empty() {
            return Err("nothing selected".into());
        }
        if paths.iter().any(|p| self.doc.is_root(p)) {
            return Err("the prefab root cannot be replaced".into());
        }
        let mut one = Entity::new("");
        one.prefab = Some(PrefabInstance::new(logical));
        self.no_circle(&[one])?;
        let put = |s: &mut Scene| self.lib.replace_with(s, paths, logical, keep);
        match self.doc.refs() {
            Refs::Prefab => trino_scene::prefab_as_scene(scene, put),
            Refs::Scene => put(scene),
        }
    }

    /// What [`Cmd::ReplaceWith`] would do, or why it can not.
    pub fn replace_report(
        &mut self,
        paths: &[Vec<usize>],
        logical: &str,
        keep: bool,
    ) -> Result<Vec<Replaced>, String> {
        // (What is under another one goes with it: as the command does.)
        let paths = &top_level(paths);
        for path in paths {
            self.only_in_prefab(path, "replace it")?;
        }
        self.look_with_parts(paths, |app, paths| {
            let mut copy = app.doc.scene.clone();
            app.replace(&mut copy, paths, logical, keep)
        })
    }

    /// [`no_circle`] for the open document.
    fn no_circle(&self, entities: &[Entity]) -> Result<(), String> {
        no_circle(&self.lib, &self.doc.kind, entities)
    }

    /// Say which comments of a file a save could not keep.
    pub(crate) fn warn_lost(&mut self, file: &Path, lost: &[String]) {
        let Some(first) = lost.first() else { return };
        for c in lost {
            self.log
                .warn(format!("{}: comment not kept: {c}", file.display()));
        }
        let first: String = first.chars().take(60).collect();
        self.log.toast(
            Level::Warn,
            format!(
                "{} {}: {} comment(s) not kept, listed in the Console: {first}",
                icon::WARNING,
                file.display(),
                lost.len()
            ),
        );
    }

    /// A content folder made after the watches were set up (`assets/trims`,
    /// `assets/surfaces`): watch it while it is there.
    fn follow_late_folder(&mut self, p: &Path) {
        let p = p.to_path_buf();
        if !p.is_dir() {
            self.watched.folders.retain(|f| f != &p);
            self.watched.trees.retain(|f| f != &p);
        } else if !self.watched.trees.contains(&p) && !self.watched.folders.contains(&p) {
            if !(self.watch_folder)(&p, false) {
                self.log.warn(format!("cannot watch {}", p.display()));
            }
            self.watched.folders.push(p);
        }
    }

    /// Follow `folder`'s files, once.
    fn watch_dir(&mut self, folder: PathBuf) {
        if self.watched.folders.contains(&folder) {
            return;
        }
        if !(self.watch_folder)(&folder, false) {
            self.log.warn(format!("cannot watch {}", folder.display()));
        }
        self.watched.folders.push(folder);
    }

    /// Follow the folder `file` is in, if it is there and not followed.
    fn follow_folder(&mut self, file: &Path) {
        if let Some(folder) = crate::scenes::folder_to_watch(file, &self.watched)
            && folder.is_dir()
        {
            self.watch_dir(folder);
        }
    }

    fn sync_files(&mut self) {
        // A scene opened from outside `scenes/` (found by Open Scene in
        // `docs/`, say) follows its file like any other.
        let folders: Vec<PathBuf> = std::iter::once(&self.doc)
            .chain(&self.open_docs)
            .chain(&self.parked)
            .flat_map(Doc::paths)
            .filter_map(|p| crate::scenes::folder_to_watch(p, &self.watched))
            .collect();
        for folder in folders {
            self.watch_dir(folder);
        }
        // A project's first story: there was no `stories/` to watch at the
        // start (a game project gets no stray folder).
        let stories = Path::new("stories");
        if !self.watched.trees.iter().any(|t| t == stories)
            && !self.watched.folders.iter().any(|f| f == stories)
            && stories.is_dir()
        {
            if !(self.watch_folder)(stories, false) {
                self.log.warn("cannot watch stories".to_string());
            }
            for (dir, deep) in STORY_SOURCES {
                let dir = Path::new(dir);
                if dir.is_dir() && !(self.watch_folder)(dir, deep) {
                    self.log.warn(format!("cannot watch {}", dir.display()));
                }
            }
            self.watched.folders.push(stories.to_path_buf());
            let root = self.project.root.clone();
            self.story.files_changed(&root);
        }
        // Assets (rebaked by the pipeline watcher).
        let mut changed_ids: Vec<u32> = Vec::new();
        let before = self.project.generation;
        let mut masters = false;
        while let Ok(changed) = self.asset_events.try_recv() {
            // (Text under `assets/` is no master, but a fake object.)
            let master = |f: &String| {
                f.starts_with("assets/") && (!f.ends_with(".ron") || f.ends_with(".prim.ron"))
            };
            self.sources_rev += changed.files.iter().any(master) as u64;
            changed_ids.extend(changed.ids);
            masters |= changed.files.iter().any(|f| is_mesh_master(f));
        }
        if !changed_ids.is_empty() {
            match self.project.reload(Some(&changed_ids)) {
                Ok(n) => {
                    // `Auto` colliders follow model edits; impostor LOD
                    // levels follow a fresh bake (its blobs changed).
                    self.lib.model_bounds = self.project.model_bounds();
                    self.lib.collision = self.ground.meshes(&self.project.assets_dir());
                    self.lib.model_submeshes = self.project.model_submeshes();
                    self.lib.model_lods = self.project.model_lods();
                    let impostors = pipeline::impostor::baked(&self.project.assets_dir());
                    if impostors != self.lib.impostors {
                        self.lib.impostors = impostors;
                    }
                    let logicals = self.project.logicals_for_ids(&changed_ids);
                    self.scene_view.upload(&self.project, &logicals);
                    self.game_view.upload(&self.project, &logicals);
                    // Brand-new assets (not in the old catalog) need a full
                    // reload so every view uploads them.
                    if logicals.len() < n {
                        let _ = self.project.reload(None);
                    }
                    // A rebake that changed only what no view shows (a baked
                    // scene's blob after a prefab was saved) is a line in the
                    // Console, not a "reloaded 0 assets" toast.
                    let count = logicals.len().max(n);
                    if count == 0 {
                        self.log.info(format!(
                            "rebaked {} file(s) the views don't draw",
                            changed_ids.len()
                        ));
                    } else {
                        self.log.toast(
                            Level::Ok,
                            format!(
                                "{} {}",
                                icon::ARROWS_CLOCKWISE,
                                if logicals.len() == 1 {
                                    format!("reloaded {}", logicals[0])
                                } else {
                                    format!("reloaded {count} assets")
                                }
                            ),
                        );
                    }
                }
                Err(e) => self
                    .log
                    .toast(Level::Error, format!("asset reload failed: {e}")),
            }
            log_load_errors(&mut self.log, &self.project);
        }
        if masters && self.project.generation == before {
            // A console's master alone: nothing of the PC's bake changed, and
            // what is made from `console_models` did.
            self.project.generation += 1;
        }
        match self.log.take_action() {
            Some(crate::log::Action::Rebake { logical }) => self.rebake(&logical),
            Some(crate::log::Action::AllowAfterSave { command }) => {
                self.after_save
                    .allow(&self.project.root, &command, true, &mut self.log);
            }
            None => {}
        }

        // Text files.
        let mut paths: Vec<PathBuf> = Vec::new();
        while let Ok(p) = self.file_events.try_recv() {
            paths.extend(p);
        }
        if paths.is_empty() {
            return;
        }
        paths.sort();
        paths.dedup();
        let cwd = std::env::current_dir().unwrap_or_default();
        let cwd_canon = std::fs::canonicalize(&cwd).unwrap_or_else(|_| cwd.clone());
        let mut level_checked = false;
        for abs in paths {
            let p = relative_to(&abs, &cwd, &cwd_canon);
            crate::surface_palette::file_changed(self, &p);
            // (The brush's own paint, which the products follow already.)
            let file = p.to_string_lossy().replace('\\', "/");
            if let Some(wrote) = self.painted.get(&file)
                && *wrote == std::fs::read(&p).ok()
            {
                continue;
            }
            let text = std::fs::read_to_string(&p).ok();
            if let Some(t) = &text
                && self.written.get(&p) == Some(t)
                && !self.takes_now(&p)
            {
                continue; // our own write, or content we already loaded
            }
            match &text {
                Some(t) => _ = self.written.insert(p.clone(), t.clone()),
                // (Back with the same text, that is news.)
                None => _ = self.written.remove(&p),
            }
            let s = p.to_string_lossy().replace('\\', "/");
            // The Accessibility checklist reads the manifest, the string
            // tables, the screens and the theme: run it again.
            if s.starts_with("assets/") || s.starts_with("ui/") {
                self.access.stale();
            }
            // A file of the document, or one its parts come from, may put
            // another entity, or part, where the one being named is.
            let prefab = s.ends_with(".prefab.ron");
            if prefab && self.names_a_part()
                || (prefab || s.ends_with(".scene.ron"))
                    && [&p, &crate::level_files::real(&p)]
                        .iter()
                        .any(|f| self.doc.holds(f))
            {
                self.end_typing();
            }
            if p == self.project.manifest_path() {
                self.follow_lods();
            }
            if s == "assets/trims" || s.starts_with("assets/trims/") && s.ends_with(".trim.ron") {
                // A project's first layout brings the folder with it, after
                // the watches were set up.
                if s == "assets/trims" {
                    self.follow_late_folder(&p);
                }
                self.project.reload_trims();
                match self.project.trim_errors.first() {
                    Some(e) => self.log.toast(Level::Error, e.clone()),
                    None => self.log.toast(
                        Level::Ok,
                        format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                    ),
                }
            } else if p == crate::audio::MixState::path(&self.project.assets_dir()) {
                // The project mix, edited outside (an agent, a text editor).
                if text.is_none() && !self.mixer.exists {
                    continue;
                }
                self.mixer.reload(text.as_deref());
                if let Some(player) = &mut self.audio.player {
                    self.mixer.apply(&mut player.audio);
                }
                match &self.mixer.error {
                    Some(e) => self.log.toast(Level::Error, e.clone()),
                    None => self.log.toast(
                        Level::Ok,
                        format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                    ),
                }
            } else if p == crate::access::AccessState::path(&self.project.root) {
                // The semantic palettes, edited outside (an agent, a text
                // editor): the Accessibility tab follows.
                if text.is_none() && !self.access.exists {
                    continue;
                }
                self.access.reload(text.as_deref());
                match &self.access.error {
                    Some(e) => self.log.toast(Level::Error, e.clone()),
                    None => self.log.toast(
                        Level::Ok,
                        format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                    ),
                }
            } else if p == crate::shipping::ShippingState::path(&self.project.root) {
                // The achievements, edited outside (an agent, `cargo xtask
                // services`): the Project tab follows.
                if text.is_none() && !self.shipping.exists {
                    continue;
                }
                self.shipping.reload(text.as_deref());
                match &self.shipping.error {
                    Some(e) => self.log.toast(Level::Error, e.clone()),
                    None => self.log.toast(
                        Level::Ok,
                        format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                    ),
                }
            } else if p == trino_scene::services::lock_path(&self.project.root) {
                self.shipping.reload_lock(&self.project.root);
            } else if p == trino_asset_pipeline::ship::path(&self.project.root) {
                // trino.toml (`cargo xtask package config set`, a text editor).
                self.project_settings_changed();
            } else if p == self.quality.path(&self.project.root) {
                // The quality presets, edited outside (`cargo xtask quality
                // set`, an agent, a text editor).
                if text.is_none() && !self.quality.exists {
                    continue;
                }
                self.quality.reload(text.as_deref());
                match &self.quality.error {
                    Some(e) => self.log.toast(Level::Error, e.clone()),
                    None => self.log.toast(
                        Level::Ok,
                        format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                    ),
                }
            } else if p == crate::tools::snap::Steps::path(&self.project.root) {
                // The project's snap steps, edited outside.
                match self.scene_view.tools.read_project(text.as_deref()) {
                    Err(e) => self.log.toast(Level::Error, e),
                    Ok(()) => self.log.toast(
                        Level::Ok,
                        format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                    ),
                }
            } else if crate::products::FOLDERS.iter().any(|d| s == *d) {
                // One of the folders the products read came or went.
                let watch = &mut self.watch_folder;
                let came =
                    crate::products::follow_folders(Path::new(""), &mut self.watched, &mut |d| {
                        watch(d, true)
                    });
                if came {
                    self.products_rev += 1;
                }
            } else if s.ends_with(trino_scene::kit::KIT_EXT) {
                // A kit (issue #370): the tab and every run follow it. Before
                // the products' folders, which `kits/` is one of.
                match self.lib.reload_file(Path::new(""), &p) {
                    Ok(Some(logical)) => {
                        self.project.generation += 1;
                        crate::kit::changed(self);
                        self.log.toast(
                            Level::Ok,
                            format!("{} {logical} updated", icon::ARROWS_CLOCKWISE),
                        );
                    }
                    Ok(None) => {}
                    Err(e) => self.log.toast(Level::Error, e),
                }
            } else if crate::products::FOLDERS
                .iter()
                .any(|d| s.strip_prefix(d).is_some_and(|r| r.starts_with('/')))
            {
                // A painted mask, a kit, the foliage rules: what the
                // products are made from is new.
                // (The rules are read into the library, which the scene is
                // resolved with; the rest only makes the products again.)
                if s.starts_with("assets/foliage/") {
                    let root = self.project.root.clone();
                    self.lib.load_foliage(&root);
                    self.project.generation += 1;
                } else {
                    self.products_rev += 1;
                }
                self.log.toast(
                    Level::Ok,
                    format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                );
            } else if s.starts_with("ui/") && s.ends_with(".ui.ron") {
                // A UI screen edited outside (an agent, a text editor,
                // `cargo xtask ui`): the UI tab follows.
                let root = self.project.root.clone();
                match self.ui_screens.file_changed(&root, &p, text.as_deref()) {
                    Some(Ok(m)) => self
                        .log
                        .toast(Level::Ok, format!("{} {m}", icon::ARROWS_CLOCKWISE)),
                    Some(Err(e)) => self.log.toast(Level::Error, e),
                    None => {}
                }
            } else if s.starts_with("stories/") && s.ends_with(".story.ron") {
                // A story edited outside: the Story tab follows.
                let root = self.project.root.clone();
                self.story.files_changed(&root);
                self.log.toast(
                    Level::Ok,
                    format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                );
            } else if s == "assets/manifest.toml"
                || s.starts_with("assets/n64/")
                || s.starts_with("assets/3ds/")
            {
                let root = self.project.root.clone();
                self.story.files_changed(&root);
            } else if s.starts_with("assets/i18n/") && s.ends_with(".ron") {
                // The string tables: the UI tab and the Localization tab.
                let root = self.project.root.clone();
                self.story.files_changed(&root);
                self.ui_screens.reload_langs(&root);
                self.localization.reload(&root);
                match &self.ui_screens.langs_error {
                    Some(e) => self.log.toast(Level::Error, e.clone()),
                    None => self.log.toast(
                        Level::Ok,
                        format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                    ),
                }
            } else if s == trino_scene::physics::PHYSICS_FILE {
                // The collision layers (issue #66), edited outside (`cargo
                // xtask physics layers`, an agent): the Project tab, the
                // Inspector's layer list and the resolved colliders follow.
                match text.as_deref().map_or(
                    Ok(Default::default()),
                    trino_scene::physics::PhysicsSettings::from_ron,
                ) {
                    Ok(settings) => {
                        if settings != self.lib.physics {
                            self.lib.physics = settings;
                            self.log.toast(
                                Level::Ok,
                                format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                            );
                        }
                    }
                    Err(e) => self
                        .log
                        .toast(Level::Error, format!("{}: {e}", p.display())),
                }
            } else if s == trino_scene::schema::PROPS_SCHEMA_FILE {
                // The props schema (issue #175): the Inspector's fields, the
                // gizmos and the scene's problems follow it.
                let read = text
                    .as_deref()
                    .map(trino_scene::schema::PropsSchema::from_ron)
                    .transpose();
                match read {
                    Ok(schema) => {
                        if schema != self.lib.props_schema {
                            self.lib.props_schema = schema;
                            self.log.toast(
                                Level::Ok,
                                format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                            );
                        }
                    }
                    Err(e) => self
                        .log
                        .toast(Level::Error, format!("{}: {e}", p.display())),
                }
            } else if s == trino_scene::tags::TAGS_FILE {
                // The project's tags (issue #335): the Inspector offers them.
                let read = text.as_deref().map(trino_scene::tags::TagList::from_ron);
                match read.transpose() {
                    Ok(tags) => {
                        if tags != self.lib.tags {
                            self.lib.tags = tags;
                            self.log.toast(
                                Level::Ok,
                                format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                            );
                        }
                    }
                    Err(e) => self
                        .log
                        .toast(Level::Error, format!("{}: {e}", p.display())),
                }
            } else if s.ends_with(".material.ron") || s.ends_with(".prefab.ron") {
                match self.lib.reload_file(Path::new(""), &p) {
                    Ok(Some(logical)) => {
                        self.material_thumbs.remove(&logical);
                        // An open prefab that changed on disk.
                        self.external_doc_change(&p);
                        self.log.toast(
                            Level::Ok,
                            format!("{} {logical} updated", icon::ARROWS_CLOCKWISE),
                        );
                    }
                    Ok(None) => {}
                    // (A prefab open here is not what its file has now.)
                    Err(_) if self.doc.holds(&p) => self.external_doc_change(&p),
                    Err(e) => self.log.toast(Level::Error, e),
                }
            } else if s == "assets/surfaces" {
                // A project's first palette brings the folder with it: watch
                // it, and take the files already there (their own events came
                // before the watch).
                self.follow_late_folder(&p);
                for file in std::fs::read_dir(&p).into_iter().flatten().flatten() {
                    let file = file.path();
                    if !file.to_string_lossy().ends_with(".palette.ron") {
                        continue;
                    }
                    match self.lib.reload_file(Path::new(""), &file) {
                        Ok(Some(_)) => self.project.generation += 1,
                        Ok(None) => {}
                        Err(e) => self.log.toast(Level::Error, e),
                    }
                }
            } else if s.ends_with(".palette.ron") {
                // A palette's entries and tints (issue #367): what is drawn
                // takes them; the bake of its textures comes on its own.
                match self.lib.reload_file(Path::new(""), &p) {
                    Ok(Some(logical)) => {
                        self.project.generation += 1;
                        self.log.toast(
                            Level::Ok,
                            format!("{} {logical} updated", icon::ARROWS_CLOCKWISE),
                        );
                    }
                    Ok(None) => {}
                    Err(e) => self.log.toast(Level::Error, e),
                }
            } else if s.ends_with(".scene.ron") {
                self.external_doc_change(&p);
            } else if s.ends_with(pipeline::particles::DEF_EXT) {
                // An effect changed on disk (an agent, a text editor): the
                // inspector and its preview follow.
                *self.particles = pipeline::particles::load_all(&self.project.assets_dir());
                self.log.toast(
                    Level::Ok,
                    format!("{} {} reloaded", icon::ARROWS_CLOCKWISE, p.display()),
                );
            } else if s.ends_with(pipeline::impostor::DEF_EXT) {
                // An agent (or another tool) edited impostor settings: show
                // them; the atlas changes when someone bakes.
                self.impostor_defs = load_impostor_defs(&self.project.assets_dir());
                self.log.toast(
                    Level::Ok,
                    format!(
                        "{} {} changed — Bake impostor (or cargo xtask impostor bake) to update",
                        icon::ARROWS_CLOCKWISE,
                        p.display()
                    ),
                );
            } else if s.ends_with("level1.txt") && !level_checked {
                level_checked = true;
                if self.level.maybe_external_reload() {
                    self.log
                        .toast(Level::Ok, "level reloaded (external change)");
                }
            }
        }
    }

    /// Every open document: the one in front, the scene under a prefab and those
    /// in tabs.
    fn docs(&self) -> impl Iterator<Item = &Doc> {
        let others = self.parked.iter().chain(&self.open_docs);
        std::iter::once(&self.doc).chain(others)
    }

    /// What the documents have to tell of their files, those behind the front
    /// one too (a save of all of them is one of theirs).
    fn say_news(&mut self) {
        let others = self.parked.iter_mut().chain(&mut self.open_docs);
        for d in std::iter::once(&mut self.doc).chain(others) {
            for news in std::mem::take(&mut d.news) {
                self.log.toast(Level::Warn, news);
            }
        }
    }

    /// Was the text the file at `path` has kept out for edits that are gone
    /// now? (The same text may come again: an undo, and a second save.)
    fn takes_now(&self, path: &Path) -> bool {
        let real = crate::level_files::real(path);
        self.docs().any(|d| d.takes_now(path) || d.takes_now(&real))
    }

    /// `path` changed on disk: the documents it is of (a scene's own tab and a
    /// level it is a part of, by this name or a link's) follow.
    fn external_doc_change(&mut self, path: &Path) {
        let real = crate::level_files::real(path);
        // (Those in a background tab too: switching back to one must not show,
        // and later save, the old content.)
        let docs = std::iter::once(&mut self.doc)
            .chain(&mut self.parked)
            .chain(&mut self.open_docs);
        for (at, doc) in docs.enumerate() {
            let Some(file) = [path, &real].into_iter().find(|f| doc.holds(f)) else {
                continue;
            };
            let name = path.display();
            let (level, said) = match doc.outside(file) {
                Outside::Same => continue,
                Outside::Read => {
                    // (A save of another tab reads a part of the one in front.)
                    self.leave_name |= at == 0;
                    (Level::Ok, format!("{name} reloaded (external change)"))
                }
                Outside::Left(why) => (Level::Warn, why),
                Outside::Gone => (
                    Level::Warn,
                    format!("{name} is not on disk any more: Save writes what is open here"),
                ),
                Outside::Broken(e) => (
                    Level::Error,
                    format!("external change is invalid: {e} (no save goes over it)"),
                ),
            };
            self.log.toast(level, said);
        }
    }

    // --------------------------------------------------------- commands --

    /// The entities at `paths` become instances of the prefab `logical`.
    pub(crate) fn replace_with(
        &mut self,
        paths: &[Vec<usize>],
        logical: &str,
        keep: bool,
    ) -> Result<(), String> {
        let mut scene = std::mem::replace(&mut *self.doc.scene, Scene::new(""));
        let done = self.replace(&mut scene, paths, logical, keep);
        *self.doc.scene = scene;
        let done = done?;
        for r in &done {
            for lost in &r.lost {
                self.log.warn(format!("{}: {lost}", r.entity));
            }
        }
        let n = done.len();
        let are = if n == 1 {
            "entity is an instance"
        } else {
            "entities are instances"
        };
        let said = format!("{} {n} {are} of {logical}", icon::PACKAGE);
        self.log.toast(Level::Ok, said);
        Ok(())
    }

    fn run_cmds(&mut self, ctx: &egui::Context) {
        let cmds = std::mem::take(&mut self.cmds);
        // (Save, Undo and another selection are of the name as it is typed.)
        if !cmds.is_empty() {
            self.finish_naming();
        }
        for cmd in cmds {
            // (One edit at a time: of two, what is followed could be another.)
            self.doc.sync();
            match self.run(cmd, ctx) {
                Ok(()) => self.say_followed(),
                Err(e) => {
                    self.followed = None;
                    self.log.toast(Level::Error, e);
                }
            }
        }
    }

    /// `cmd`, by [`run`](Self::run): the paths in it are the scene's as it is.
    pub(crate) fn run_one(&mut self, cmd: Cmd, ctx: &egui::Context) -> Result<(), String> {
        match cmd {
            Cmd::Select(path) => {
                // Selecting an entity or nothing leaves the asset shown in
                // the Inspector: nothing selected is the scene's settings.
                self.doc.select_only(path);
                self.asset_sel = None;
            }
            Cmd::SceneSettings => {
                self.doc.select_only(None);
                self.asset_sel = None;
                self.focus_tab = Some(Tab::Inspector);
            }
            Cmd::ToggleSelect(path) => {
                self.doc.toggle(path);
                self.asset_sel = None;
            }
            Cmd::SelectMany(mut paths) => {
                // (A box around an instance has its parts in it.)
                let whole: HashSet<Vec<usize>> = paths.iter().cloned().collect();
                paths.retain(|p| crate::parts::split(p).is_none_or(|(i, _)| !whole.contains(i)));
                let n = paths.len();
                self.doc.select_many(paths);
                if n > 0 {
                    self.asset_sel = None;
                    self.log.info(format!("selected {n} entities"));
                }
            }
            Cmd::SelectAll => {
                let mut all = Vec::new();
                for i in 0..self.doc.scene.entities.len() {
                    all.push(vec![i]);
                }
                all.retain(|p| !self.doc.is_away(p));
                self.doc.select_many(all);
            }
            Cmd::DeleteSelection => {
                let mut sel = self.doc.selection();
                sel.retain(|p| !self.doc.is_root(p));
                if sel.is_empty() {
                    return Err("the prefab root cannot be deleted".into());
                }
                let gone = self.doc.scene.take(&sel);
                self.doc.select_only(None);
                self.log.info(format!("deleted {}", named(&gone)));
            }
            Cmd::DuplicateSelection => self.duplicate(self.doc.selection(), 1.0)?,
            Cmd::DuplicateInPlace => self.duplicate(self.doc.selection(), 0.0)?,
            Cmd::SelectChildren => {
                let scene = &self.doc.scene;
                let mut all = Vec::new();
                for p in self.doc.selection() {
                    let n = scene.get(&p).map_or(0, |e| e.children.len());
                    all.extend((0..n).map(|i| [&p[..], &[i]].concat()));
                }
                if all.is_empty() {
                    return Err("nothing is under what is selected".into());
                }
                all.sort();
                self.doc.select_many(all);
            }
            Cmd::SelectMatching => {
                let mut outline = std::mem::take(&mut self.outline);
                outline.follow(self);
                let found = outline.found().map(<[_]>::to_vec).map_err(str::to_string);
                let away = outline.found_away();
                self.outline = outline;
                let found = found?;
                if found.is_empty() {
                    return Err(match away {
                        0 => "the Hierarchy's search finds nothing".into(),
                        n => format!(
                            "the Hierarchy's search finds nothing to select: {n} in files put away"
                        ),
                    });
                }
                self.log.info(format!("selected {} entities", found.len()));
                self.doc.select_many(found);
                self.asset_sel = None;
            }
            Cmd::Align(axis, to) => {
                let sel = self.doc.selection();
                let n = crate::ops::align(&mut self.doc.scene, &sel, axis, to);
                if n == 0 {
                    return Err("align needs at least two selected entities".into());
                }
            }
            Cmd::Distribute(axis) => {
                let sel = self.doc.selection();
                let n = crate::ops::distribute(&mut self.doc.scene, &sel, axis);
                if n == 0 {
                    return Err("distribute needs at least three selected entities".into());
                }
            }
            Cmd::ArrayCopies { count, step } => {
                let sel = self
                    .doc
                    .sel
                    .active()
                    .cloned()
                    .ok_or("select an entity to array")?;
                if self.doc.is_prefab() && sel == [0] {
                    return Err("array the prefab's children, not its root".into());
                }
                let refs = self.doc.refs();
                let scene = &mut self.doc.scene;
                let new = crate::ops::array(scene, &sel, count, step, refs, &self.lib);
                self.log.info(format!("array: {} copies", new.len()));
                let mut all = vec![sel];
                all.extend(new);
                self.doc.select_many(all);
            }
            Cmd::DropToSurface => {
                self.resolve_now();
                let boxes: Vec<(Vec<usize>, trino_core::Aabb)> = self
                    .resolved
                    .items
                    .iter()
                    .filter_map(|item| {
                        let (id, _) = item.model.as_ref()?;
                        let m = self.project.model_by_id(*id)?;
                        let local = trino_core::Aabb::new(
                            trino_core::Vec3::new(m.min[0], m.min[1], m.min[2]),
                            trino_core::Vec3::new(m.max[0], m.max[1], m.max[2]),
                        );
                        Some((item.owner.clone(), local.transformed(&item.matrix)))
                    })
                    .collect();
                for path in self.doc.selection() {
                    let own = boxes
                        .iter()
                        .filter(|(o, _)| o.starts_with(&path))
                        .map(|(_, b)| *b)
                        .reduce(|a, b| a.union(&b));
                    let others: Vec<trino_core::Aabb> = boxes
                        .iter()
                        .filter(|(o, _)| !o.starts_with(&path))
                        .map(|(_, b)| *b)
                        .collect();
                    crate::ops::drop_to_surface(&mut self.doc.scene, &path, own, &others);
                }
            }
            Cmd::ApplyOverrides(path) => self.apply_to_prefab(&path, None)?,
            Cmd::ApplyChange(path, change) => self.apply_to_prefab(&path, Some(&change))?,
            Cmd::RevertChange(path, change) => {
                let mut e = self.doc.scene.own(&path);
                let inst = e.as_mut().and_then(|e| e.prefab.as_mut());
                let taken = inst.and_then(|i| i.take(&change));
                taken.ok_or("the instance does not change that any more")?;
            }
            Cmd::RevertOverrides(paths) => {
                let mut n = 0;
                for path in &paths {
                    let mut e = self.doc.scene.own(path);
                    if let Some(inst) = e.as_mut().and_then(|e| e.prefab.as_mut()) {
                        n += usize::from(!inst.overrides.is_empty());
                        inst.overrides.clear();
                    }
                }
                if n == 0 {
                    return Err("nothing selected changes its prefab".into());
                }
                let of = if n == 1 { "instance" } else { "instances" };
                self.log.info(format!("{n} {of} as the prefab again"));
            }
            Cmd::SavePrefab(logical) => {
                let prefab = self
                    .lib
                    .prefabs
                    .get(&logical)
                    .ok_or("unknown prefab")?
                    .clone();
                let file = Library::prefab_file(Path::new(""), &logical);
                self.save_prefab_file(file, &prefab)?;
            }
            Cmd::PlayHere => self.start_play_here(),
            Cmd::RunInBrowser => self.run_in_browser(),
            Cmd::ExportWeb(out) => self.export_web(out),
            Cmd::StopPlayHere => self.stop_play_here(),
            Cmd::PausePlay => self.pause_play()?,
            Cmd::StepPlay => self.step_play()?,
            Cmd::ImportFiles(files) => {
                for f in files {
                    match self.import_file(&f) {
                        Ok(msg) => self.log.toast(Level::Ok, msg),
                        Err(e) => self.log.toast(Level::Error, e),
                    }
                }
            }
            Cmd::FocusTab(tab) => self.focus_tab = Some(tab),
            Cmd::ToggleOrtho => self.scene_view.cam.ortho = !self.scene_view.cam.ortho,
            Cmd::SwitchScene(i) => {
                if i >= self.open_docs.len() {
                    return Ok(());
                }
                if self.doc.is_prefab() {
                    self.run(Cmd::ExitPrefab, ctx)?;
                }
                let leaving = self.doc.path.clone();
                std::mem::swap(&mut self.doc, &mut self.open_docs[i]);
                self.swap_scene_view(&leaving);
                self.asset_sel = None;
                crate::scenes::remember(&self.project.root, &self.doc.path);
            }
            Cmd::CloseScene(i) => {
                if i >= self.open_docs.len() {
                    return Ok(());
                }
                if self.open_docs[i].dirty() {
                    // Ask, as on leaving: a silent save would also write
                    // over a change someone made to the file meanwhile.
                    self.closing_tab = Some(self.open_docs[i].path.clone());
                    self.closing = Some(Leave::Tab);
                    return Ok(());
                }
                let d = self.open_docs.remove(i);
                self.log.info(format!("closed {}", d.path.display()));
            }
            Cmd::SelectAsset(a) => {
                self.asset_sel = Some(a);
                self.doc.select_only(None);
            }
            Cmd::Create { parent, entity } => {
                let mut entity = *entity;
                // Prefab documents have exactly one root.
                let parent = parent.or(self.doc.is_prefab().then(|| self.doc.root()));
                self.no_circle(std::slice::from_ref(&entity))?;
                entity.name = self.doc.scene.unique_name(&entity.name);
                entity.part = self.doc.active_part();
                let path = self
                    .doc
                    .scene
                    .insert(parent.as_deref(), entity)
                    .ok_or("cannot create there")?;
                if let Some(p) = &parent {
                    self.collapsed.remove(p);
                }
                self.doc.select_only(Some(path));
                self.asset_sel = None;
            }
            Cmd::AddDecal(entity, make_static) => {
                // (Before the projector goes in: the path is of the scene as
                // it is. One undo step, both.)
                if let Some(path) = make_static {
                    let e = self.doc.scene.get_mut(&path).ok_or("the surface is gone")?;
                    e.fixed = Some(true);
                    self.log.info(format!("{} is now static", e.name));
                }
                let material = entity.decal.as_ref().map(|d| d.material.clone());
                self.run(
                    Cmd::Create {
                        parent: None,
                        entity,
                    },
                    ctx,
                )?;
                if let Some(material) = material {
                    self.require_textures(&material);
                }
            }
            Cmd::Delete(path) => {
                if self.doc.is_root(&path) {
                    return Err("the prefab root cannot be deleted".into());
                }
                let e = self.doc.scene.remove(&path).ok_or("nothing to delete")?;
                self.doc.select_only(None);
                self.log.info(format!("deleted {}", e.name));
            }
            Cmd::Duplicate(path) => self.duplicate(vec![path], 1.0)?,
            Cmd::WrapInCell => self.wrap_in_cell(ctx)?,
            Cmd::Reparent { from, to } => self.move_to(vec![from], to, usize::MAX)?,
            Cmd::Move { paths, to, at } => self.move_to(paths, to, at)?,
            Cmd::MoveInFile { paths, at, whose } => {
                if let Some(part) = whose.checked_sub(1) {
                    self.doc.writable(part)?;
                }
                self.move_to(paths, None, at)?;
                for path in self.doc.selection() {
                    if self.doc.whose(&path) != whose
                        && let Some(e) = self.doc.scene.get_mut(&path)
                    {
                        e.part = whose as u16;
                    }
                }
                self.doc.prune_selection();
            }
            Cmd::AddPart(name) => {
                self.doc.add_part(&name)?;
                self.log.toast(
                    Level::Ok,
                    format!("{} `{name}` is a part of this level", icon::FILE_PLUS),
                );
            }
            Cmd::RemovePart(i) => {
                let name = self.doc.scene.parts.get(i).cloned().unwrap_or_default();
                self.doc.remove_part(i)?;
                self.log.toast(
                    Level::Ok,
                    format!("`{name}` is no part of this level any more; its file stays"),
                );
            }
            Cmd::MoveToFile(paths, whose) => {
                // (Asked first: nothing follows a move that is refused.)
                if let Some(part) = whose.checked_sub(1) {
                    self.doc.writable(part)?;
                }
                // What is under a root goes to the root.
                let under = top_level(&paths).into_iter().filter(|p| p.len() > 1);
                self.follow(Reshape::Move {
                    paths: &under.collect::<Vec<_>>(),
                    parent: None,
                    at: usize::MAX,
                })?;
                self.doc.move_to_part(&paths, whose)?;
            }
            Cmd::ActiveFile(whose) => {
                let part = whose
                    .checked_sub(1)
                    .and_then(|i| self.doc.scene.parts.get(i));
                self.doc.active = part.cloned().unwrap_or_default();
            }
            Cmd::PutAway(i, away) => self.doc.set_away(i, away),
            Cmd::MakePrefab(path, name) => {
                let logical = self.new_prefab(&name)?;
                let prefab = self.lib.make_prefab(&mut self.doc.scene, &path, &logical)?;
                let file = Library::prefab_file(Path::new(""), &logical);
                self.write_echo(file.clone(), prefab.to_ron())?;
                self.after_save.saved(&file);
                self.log
                    .toast(Level::Ok, format!("{} created {logical}", icon::PACKAGE));
            }
            Cmd::MakeVariant(of, name) => self.make_variant(of, &name)?,
            Cmd::ReplaceWith {
                paths,
                logical,
                keep,
            } => self.replace_with(&paths, &logical, keep)?,
            Cmd::Unpack(path) => {
                let unpack = |s: &mut Scene| self.lib.unpack(s, &path);
                match self.doc.refs() {
                    Refs::Prefab => trino_scene::prefab_as_scene(&mut self.doc.scene, unpack)?,
                    Refs::Scene => unpack(&mut self.doc.scene)?,
                };
                self.collapsed.remove(&path);
                self.log
                    .toast(Level::Ok, "prefab unpacked (instance made real)");
            }
            Cmd::PutBack {
                instance,
                under,
                name,
            } => {
                let tree = self.part_tree(&instance).ok_or("the instance is gone")?;
                let mut at = tree;
                let mut target = String::new();
                for i in under {
                    at = at.children.get(i).ok_or("the part is gone")?;
                    target = format!("{target}{}/", at.name);
                }
                target.push_str(&name);
                let mut e = self.doc.scene.own(&instance);
                let inst = e.as_mut().and_then(|e| e.prefab.as_mut());
                let all = &mut inst.ok_or("the instance is gone")?.overrides;
                let was = all.len();
                all.retain(|o| !(o.removed && o.target.trim_matches('/') == target));
                if all.len() == was {
                    return Err(format!("`{target}` is not out of the instance"));
                }
            }
            Cmd::EditPrefab(logical) => {
                if !self.lib.prefabs.contains_key(&logical) {
                    return Err(format!("unknown prefab `{logical}`"));
                }
                if let Some(why) = self.lib.broken(&logical) {
                    return Err(format!("`{logical}` can not be opened: {why}"));
                }
                let path = Library::prefab_file(Path::new(""), &logical);
                // (Asked before anything moves.)
                prefab_text(&path)?;
                if self.doc.is_prefab() {
                    self.run(Cmd::ExitPrefab, ctx)?;
                }
                let known = self.lib.prefabs.get(&logical).ok_or("unknown prefab")?;
                // The file may be newer than the library, and it is its text that
                // a save takes for the one that was opened.
                let text = prefab_text(&path)?;
                let prefab = Prefab::from_ron(&text).unwrap_or_else(|_| known.clone());
                let doc = Doc::prefab(logical.clone(), path, &prefab, text);
                self.parked = Some(std::mem::replace(&mut self.doc, doc));
                self.scene_view.look_through(None);
                self.parked_cam = Some(self.scene_view.cam);
                self.asset_sel = None;
                if self.doc.is_variant() {
                    self.expanded.insert(vec![0]);
                }
                // Frame the prefab once it has been resolved this frame.
                self.cmds.push(Cmd::Focus(vec![0]));
                self.log.info(format!(
                    "editing {logical} — every instance updates on save"
                ));
            }
            Cmd::ExitPrefab => {
                if !self.doc.is_prefab() {
                    return Ok(());
                }
                // (With nothing of its own to write, another program's text is
                // left as it is, and there is nothing to stay for.)
                if self.doc.has_own_work() {
                    self.save_doc(Saving::OnTheWay)?;
                }
                if let Some(scene) = self.parked.take() {
                    self.scene_view.look_through(None);
                    self.doc = scene;
                }
                if let Some(cam) = self.parked_cam.take() {
                    self.scene_view.cam = cam;
                }
            }
            Cmd::Focus(path) => {
                // Resolve now: the document may have just changed (prefab mode).
                self.resolve_now();
                let input = self.view_input();
                if let Some((c, r)) = crate::viewport::selection_sphere(&input, &path) {
                    self.scene_view.cam.focus(c, r);
                }
            }
            Cmd::Copy(path) => self.copy(ctx, &[path])?,
            Cmd::CopySelection => self.copy(ctx, &self.doc.selection())?,
            Cmd::PasteEntities(mut clip) => {
                // Beside what is selected, after its last sibling.
                let mut parent = self.doc.sel.active().cloned();
                parent.as_mut().map(Vec::pop);
                let mut parent = parent.filter(|p| !p.is_empty());
                if self.doc.is_prefab() {
                    let root = self.doc.root();
                    parent = parent.filter(|p| p.starts_with(&root)).or(Some(root));
                }
                // (At the root of a level in several files, in the one picked.)
                if parent.is_none() {
                    let part = self.doc.active_part();
                    clip.entities.iter_mut().for_each(|e| e.part = part);
                }
                self.no_circle(&clip.entities)?;
                let refs = self.doc.refs();
                let scene = &mut self.doc.scene;
                let new = clip.paste(scene, parent.as_deref(), usize::MAX, refs, &self.lib);
                self.doc.select_many(new.ok_or("cannot create there")?);
                self.asset_sel = None;
            }
            Cmd::CopyValues(part) => {
                let e = self.doc.sel.active();
                let e = e.and_then(|p| self.doc.scene.get(p));
                let e = e.ok_or("nothing selected")?;
                ctx.copy_text(crate::multi::clip::copy(e, &part)?);
                self.log.toast(
                    Level::Ok,
                    format!("{} copied the values of {}", icon::COPY, part.label()),
                );
            }
            Cmd::PasteValues(part) => {
                let to = PasteTo::Values(part, self.doc.sel.rev());
                self.ask_for_clipboard(ctx, to);
            }
            Cmd::Warn(says) => self.log.toast(Level::Warn, says),
            Cmd::ReimportAll => self.rebake(REIMPORT_ALL),
            Cmd::Paste => {
                self.ask_for_clipboard(ctx, PasteTo::Scene);
            }
            Cmd::Open(d) => {
                self.dialog_error = None;
                self.dialog_of = None;
                self.dialog = Some(d);
            }
            // On an entity, a material is its model's.
            Cmd::AddAssetUnder(AssetPayload::Material(l), path) => {
                let platform = self.scene_view.target();
                let target = crate::dress::Target::row(&self.doc.scene, &path, platform);
                self.run(Cmd::PutMaterial(target, l), ctx)?;
            }
            Cmd::PutMaterial(target, material) => {
                crate::dress::put(&mut self.doc.scene, &self.lib, &target, &material)?;
                let on = target.label(&self.doc.scene);
                self.log.info(format!("{material} on {on}"));
            }
            Cmd::AddAssetUnder(payload, parent) => {
                self.run(Cmd::AddAsset(payload, None), ctx)?;
                // Re-target the Create just queued at the requested parent.
                if let Some(Cmd::Create { parent: p, entity }) = self.cmds.last_mut() {
                    *p = Some(parent);
                    if entity.sprite.is_none() {
                        entity.transform.pos = [0.0; 3];
                    }
                }
            }
            Cmd::AddAsset(payload, at) => {
                let at = at.unwrap_or(self.scene_view.cam.target);
                let at = [snap_half(at.x), snap_half(at.y.max(0.0)), snap_half(at.z)];
                let entity = match &payload {
                    AssetPayload::Model(l) => {
                        let name = l.rsplit('/').next().unwrap_or("model").to_string();
                        let mut e = Entity::new(name).with_model(ModelComponent::new(l.clone()));
                        e.transform.pos = at;
                        e
                    }
                    AssetPayload::Prefab(l) => {
                        let name = l.rsplit('/').next().unwrap_or("prefab").to_string();
                        let mut e = Entity::new(name);
                        e.prefab = Some(PrefabInstance::new(l.clone()));
                        e.transform.pos = at;
                        e
                    }
                    AssetPayload::Sprite(l) => {
                        let name = l.rsplit('/').next().unwrap_or("sprite").to_string();
                        let mut e = Entity::new(name);
                        e.sprite = Some(SpriteComponent::new(l.clone()));
                        e.transform.pos = [144.0, 104.0, 0.0];
                        e
                    }
                    AssetPayload::Effect(l) => {
                        let name = l.strip_prefix("particles/").unwrap_or(l);
                        crate::panels::hierarchy::new_effect(name, at)
                    }
                    AssetPayload::Material(l) => {
                        return Err(format!("{l} is a material: drop it on a model"));
                    }
                };
                self.no_circle(std::slice::from_ref(&entity))?;
                self.cmds.push(Cmd::Create {
                    parent: None,
                    entity: Box::new(entity),
                });
            }
            Cmd::DropRipple(path) => self.drop_ripple(&path),
            Cmd::Kit(cmd) => crate::kit::apply(self, cmd),
            Cmd::SaveMaterial(logical) => {
                // The in-memory library already has the edit (views update
                // live); the file is written once the interaction settles.
                self.pending_materials.insert(logical);
            }
            Cmd::NewMaterial(name, def, assign) => {
                if Named::of(&name, "materials", self.lib.materials.keys()) != Named::Good {
                    return Err(format!("`{name}` is not a valid material name"));
                }
                let logical = format!("materials/{name}");
                if self.lib.materials.contains_key(&logical) {
                    return Err(format!("{logical} already exists"));
                }
                // A file the library could not read (a syntax error) is not
                // in it, but it is somebody's work: never write over it.
                let file = Library::material_file(Path::new(""), &logical);
                if file.exists() {
                    return Err(format!(
                        "{} exists but could not be read (see the Console): fix or remove it",
                        file.display()
                    ));
                }
                self.lib.materials.insert(logical.clone(), *def);
                self.run(Cmd::SaveMaterial(logical.clone()), ctx)?;
                // Made for an entity (the Inspector's "+"): it gets the
                // material and stays selected. Made from the Assets panel:
                // the new material shows in the Inspector.
                match assign.filter(|p| self.doc.scene.get(p).is_some_and(|e| e.model.is_some())) {
                    Some(path) => {
                        if let Some(m) =
                            self.doc.scene.get_mut(&path).and_then(|e| e.model.as_mut())
                        {
                            m.material = Some(logical.clone());
                        }
                    }
                    None => {
                        self.asset_sel = Some(AssetSel::Material(logical.clone()));
                        self.doc.select_only(None);
                    }
                }
                self.log
                    .toast(Level::Ok, format!("{} created {logical}", icon::PALETTE));
            }
            Cmd::CreateProxy(name, prim, add) => {
                let logical = self.project.create_proxy(&name, &prim)?;
                self.log.toast(
                    Level::Ok,
                    format!("{} fake object {logical} created", icon::GHOST),
                );
                // The asset watcher bakes it (~200 ms) and every view
                // uploads it; baking here too would race that thread.
                if add {
                    self.run(Cmd::AddAsset(AssetPayload::Model(logical), None), ctx)?;
                }
            }
            Cmd::SaveProxy(logical, prim) => {
                if let Some(m) = self.project.models.get_mut(&logical) {
                    m.proxy = Some(prim.clone());
                }
                self.pending_proxies.insert(logical, prim);
            }
            Cmd::SaveImpostor(name, def) => {
                let path = pipeline::impostor::save_def(&self.project.assets_dir(), &name, &def)?;
                self.written.insert(
                    path.clone(),
                    std::fs::read_to_string(&path).unwrap_or_default(),
                );
                self.impostor_defs.insert(name, def);
            }
            Cmd::BakeImpostor(name) => {
                let r = pipeline::impostor::bake(&self.project.assets_dir(), &name)?;
                self.log.toast(
                    Level::Ok,
                    format!(
                        "{} impostor {name}: {} views, {}x{} atlas, N64 {}x{} CI4{}",
                        icon::IMAGE_SQUARE,
                        r.pc.impostor.views,
                        r.pc.width,
                        r.pc.height,
                        r.n64.width,
                        r.n64.height,
                        if r.written.is_empty() {
                            " (unchanged)"
                        } else {
                            ""
                        }
                    ),
                );
                for f in &r.written {
                    self.log.info(format!("wrote assets/{f}"));
                }
                // The asset watcher rebakes the sprite and the blob; the
                // library picks the tables up on that reload.
            }
            Cmd::NewParticles(name) => {
                let sprite = self
                    .project
                    .sprites
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| "sprites/particle".into());
                let def = pipeline::particles::ParticlesDef::new(sprite);
                let assets = self.project.assets_dir();
                pipeline::particles::save(&assets, &name, &def)?;
                let file = pipeline::particles::def_file(&assets, &name);
                self.written.insert(file, def.to_ron());
                self.particles.insert(name.clone(), def);
                self.asset_sel = Some(AssetSel::Particles(name.clone()));
                self.log.toast(
                    Level::Ok,
                    format!("{} particles/{name} created", icon::SPARKLE),
                );
            }
            Cmd::ExportPose {
                model,
                clip,
                time,
                name,
            } => {
                let e = trino_asset_pipeline::anim::export_pose(
                    &self.project.assets_dir(),
                    &model,
                    clip.as_deref(),
                    time,
                    &name,
                )?;
                self.log.toast(
                    Level::Ok,
                    format!(
                        "{} {} exported: {} tris, N64 ≈{:.1} ms per draw",
                        icon::CUBE,
                        e.logical,
                        e.tris,
                        e.n64_us as f32 / 1000.0
                    ),
                );
                self.log.info(format!("wrote assets/{}", e.file));
            }
            Cmd::SetClipEvents {
                model,
                clip,
                events,
            } => {
                self.project.set_clip_events(&model, &clip, &events)?;
                // Shown at once; the watcher's rebake brings the blob.
                if let Some(m) = self.project.models.get_mut(&model) {
                    if events.is_empty() {
                        m.events.remove(&clip);
                    } else {
                        m.events.insert(clip.clone(), events.clone());
                    }
                }
                self.log.info(format!(
                    "{model}: clip `{clip}` has {} event(s) (manifest events.{clip})",
                    events.len()
                ));
            }
            Cmd::SetRootMotion { model, clips } => {
                self.project.set_root_motion(&model, &clips)?;
                if let Some(m) = self.project.models.get_mut(&model) {
                    m.root_motion = clips.clone();
                }
                self.log.info(format!(
                    "{model}: root motion on [{}] (manifest root_motion)",
                    clips.join(", ")
                ));
            }
            Cmd::RetargetModel(name, file) => {
                self.project.retarget_model(&name, &file)?;
                self.log.toast(
                    Level::Ok,
                    format!("models/{name} now uses {file} — same handle, every reference kept"),
                );
            }
            Cmd::SetModelAo(name, ao) => {
                self.project.set_model_ao(&name, ao.as_ref())?;
                // The inspector shows the manifest at once: a convex model
                // bakes to the same bytes, and the watcher reports nothing.
                if let Some(m) = self.project.models.get_mut(&format!("models/{name}")) {
                    m.ao = ao.clone();
                }
                self.log.toast(
                    Level::Ok,
                    match ao {
                        Some(_) => format!(
                            "models/{name}: baking ambient occlusion into its vertex colors"
                        ),
                        None => format!("models/{name}: baked ambient occlusion removed"),
                    },
                );
            }
            Cmd::SetModelRelief(name, edges) => {
                self.project
                    .set_model_relief_edges(&name, edges.as_deref())?;
                if let Some(m) = self.project.models.get_mut(&format!("models/{name}")) {
                    m.relief = edges.as_deref().cloned();
                }
                self.log.toast(
                    Level::Ok,
                    match edges {
                        Some(_) => format!("models/{name}: cutting the relief of its edges"),
                        None => format!("models/{name}: relief edges removed"),
                    },
                );
            }
            Cmd::SetModelLods(name, lods) => {
                self.project.set_model_lods(&name, lods.as_ref())?;
                self.follow_lods();
                self.log.toast(
                    Level::Ok,
                    match lods {
                        Some(_) => format!("models/{name}: making its levels of detail"),
                        None => format!("models/{name}: no levels of detail made any more"),
                    },
                );
            }
            Cmd::SetTextureFormat(logical, platform, format) => {
                self.project
                    .set_texture_format(&logical, platform, format.as_deref())?;
                self.log.info(format!(
                    "{logical}: {} format {}",
                    platform.key(),
                    format.as_deref().unwrap_or("default")
                ));
            }
            Cmd::SetAssetGroups(logical, groups) => {
                self.project.set_groups(&logical, &groups)?;
                self.groups.sync(&self.project.manifest_path());
                self.log
                    .info(format!("{logical}: groups {:?}", self.groups.of(&logical)));
            }
            Cmd::AddGroup(name) => {
                self.project.add_group(&name)?;
                self.groups.sync(&self.project.manifest_path());
                self.log.info(format!("declared group `{name}`"));
            }
            Cmd::SetAudioKey(logical, key, value) => {
                self.project
                    .set_audio_key(&logical, key, value.as_deref())?;
                self.log.info(format!(
                    "{logical}: {key} {}",
                    value.as_deref().unwrap_or("default")
                ));
            }
            Cmd::SetAudioPlatform(logical, key, platform, value) => {
                self.project
                    .set_audio_platform(&logical, key, platform, value.as_deref())?;
                self.log.info(format!(
                    "{logical}: {} {key} {}",
                    platform.key(),
                    value.as_deref().unwrap_or("default")
                ));
            }
            Cmd::PlayAudio(logical, platform) => self.play_audio(&logical, platform)?,
            Cmd::StopAudio => {
                if let Some(p) = &mut self.audio.player {
                    p.stop();
                }
            }
            Cmd::SetSpriteIcon(logical, icon) => {
                self.project.set_sprite_icon(&logical, icon.as_deref())?;
                self.log.info(format!(
                    "{logical}: cvd_icon {}",
                    icon.as_deref().unwrap_or("none")
                ));
            }
            Cmd::SetSpriteMipmaps(logical, chain) => {
                self.project.set_sprite_mipmaps(&logical, chain)?;
                self.log.info(format!(
                    "{logical}: {}",
                    crate::panels::texture::mipmaps_text(chain)
                ));
            }
            Cmd::SetSpriteKind(logical, kind) => {
                self.project.set_sprite_kind(&logical, kind)?;
                self.log.info(format!("{logical}: {}", kind.describe()));
            }
            Cmd::SetTextureKey(logical, key, value) => {
                self.project
                    .set_texture_key(&logical, key, value.as_deref())?;
                self.log.info(format!(
                    "{logical}: {key} {}",
                    value.as_deref().unwrap_or("default")
                ));
            }
            Cmd::OpenScene(path) => {
                // One spelling per file: `./scenes/a.scene.ron`, an absolute
                // path and `scenes/a.scene.ron` are the same tab, and the
                // file watcher reports the last.
                let path = crate::scenes::normalize(&self.project.root, &path);
                // Read and parse before anything moves: a scene that fails
                // to open leaves the editor as it was.
                let already = self.doc.path == path && !self.doc.is_prefab()
                    || self.parked.as_ref().is_some_and(|d| d.path == path)
                    || self.open_docs.iter().any(|d| d.path == path);
                let loaded = if already {
                    None
                } else {
                    let text = std::fs::read_to_string(&path)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    let doc = Doc::open(path.clone(), text)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    Some(doc)
                };
                if self.doc.is_prefab() {
                    self.run(Cmd::ExitPrefab, ctx)?;
                }
                // Already open in a tab: bring it to front.
                if let Some(i) = self.open_docs.iter().position(|d| d.path == path) {
                    return self.run(Cmd::SwitchScene(i), ctx);
                }
                let Some(doc) = loaded else {
                    return Ok(());
                };
                let broken = doc.broken_parts();
                self.show_scene(doc);
                self.log
                    .toast(Level::Ok, format!("opened {}", path.display()));
                for why in broken {
                    self.log.toast(Level::Error, why);
                }
            }
            Cmd::NewScene(name) => {
                if !pipeline::manifest::edit::valid_name(&name) {
                    return Err(format!("`{name}` is not a valid scene name"));
                }
                let path = crate::scenes::path_for(&name);
                self.is_free(&path)?;
                // A prefab open for editing goes back to its scene first
                // (saved), so the scene it was parked over is not lost.
                if self.doc.is_prefab() {
                    self.run(Cmd::ExitPrefab, ctx)?;
                }
                let mut scene = Scene::new(name);
                let mut ground = Entity::new("spawn");
                // (Not where the project's tag list would refuse it.)
                if self.lib.tags.as_ref().is_none_or(|t| t.has("spawn")) {
                    ground.tags.push("spawn".into());
                }
                scene.entities.push(ground);
                // The scene in front stays open in its tab, edits and all.
                self.show_scene(Doc::scene(path, scene, String::new()));
                self.save_doc(Saving::Asked)?;
            }
            Cmd::PickScene => {
                self.scene_picker = Some(ScenePicker::new(&self.project.root));
            }
            Cmd::SaveSceneAs(name) => {
                if self.doc.is_prefab() {
                    return Err("Save As writes a scene: go back to the scene first".into());
                }
                if !pipeline::manifest::edit::valid_name(&name) {
                    return Err(format!("`{name}` is not a valid scene name"));
                }
                let path = crate::scenes::path_for(&name);
                self.is_free(&path)?;
                if !self.doc.scene.parts.is_empty() && self.doc.path.parent() != path.parent() {
                    return Err(format!(
                        "the parts of this level are files beside {}: a copy in another folder \
                         would not find them",
                        self.doc.path.display()
                    ));
                }
                let old = self.doc.path.clone();
                self.doc.is_at(path.clone());
                let named = std::mem::replace(&mut self.doc.scene.name, name);
                let kept = match self.save_front(Saving::Asked, &mut Vec::new()) {
                    Ok(kept) => kept,
                    Err(e) => {
                        self.doc.scene.name = named;
                        self.doc.is_at(old);
                        return Err(e);
                    }
                };
                if let Some(cam) = self.scene_cams.remove(&old) {
                    self.scene_cams.insert(path.clone(), cam);
                }
                crate::scenes::remember(&self.project.root, &path);
                // (The copy is written; a paint file is not.)
                if let Some(e) = kept {
                    return Err(e);
                }
            }
            Cmd::Revert => {
                let path = self.doc.path.clone();
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("nothing to revert to: {}: {e}", path.display()))?;
                self.doc
                    .revert(text.clone())
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                self.written.insert(path.clone(), text);
                // The strokes since the save go with the edits, and come back
                // with them.
                let strokes = self.discard_paint(&path);
                if !strokes.is_empty() {
                    self.doc.amend_beside(crate::doc::Beside::Paint(strokes));
                }
                for why in self.doc.broken_parts() {
                    self.log.toast(Level::Error, why);
                }
                self.log.toast(
                    Level::Ok,
                    format!(
                        "{} reverted to {} (Ctrl+Z brings the edits back)",
                        icon::ARROWS_CLOCKWISE,
                        path.display()
                    ),
                );
            }
            Cmd::CreateEmpty(child) => {
                let parent = self.doc.sel.active().cloned().filter(|_| child);
                let t = self.scene_view.cam.target;
                let mut e = Entity::new("empty");
                if parent.is_none() {
                    e = e.at([(t.x * 2.0).round() / 2.0, 0.0, (t.z * 2.0).round() / 2.0]);
                }
                self.run(
                    Cmd::Create {
                        parent,
                        entity: Box::new(e),
                    },
                    ctx,
                )?;
            }
            Cmd::MoveToView => {
                let paths = self.doc.selection();
                if paths.is_empty() {
                    return Err("Move To View needs a selection".into());
                }
                // The active entity lands on the view's pivot; the rest of
                // the selection keeps its offsets to it.
                let active = self
                    .doc
                    .sel
                    .active()
                    .cloned()
                    .unwrap_or_else(|| paths[0].clone());
                let from = crate::ops::world_position(&self.doc.scene, &active)
                    .ok_or("the selection is gone")?;
                let delta = self.scene_view.cam.target - from;
                for p in top_level(&paths) {
                    if let Some(w) = crate::ops::world_position(&self.doc.scene, &p) {
                        crate::ops::set_world_position(&mut self.doc.scene, &p, w + delta);
                    }
                }
            }
            Cmd::AlignWithView => {
                let path = self
                    .doc
                    .sel
                    .active()
                    .cloned()
                    .ok_or("Align With View needs a selected entity")?;
                let mut cam = self.scene_view.cam;
                // (Behind another tab it is not drawn: it is where it goes,
                // and may have left the camera it looked through.)
                if !self.scene_view.shown(ctx) {
                    cam.settle();
                }
                let through = self.scene_view.through().filter(|t| !t.left(&cam));
                // (The view's own has no roll; the camera's may.)
                let (eye, rotation) = match through {
                    // (Both of the scene with the parts open, or without.)
                    Some(t) if self.as_open(&t.path) == path => {
                        let name = t.name();
                        self.log.info(format!("the view is through {name} already"));
                        return Ok(());
                    }
                    Some(t) => (t.camera.eye, crate::gizmo::rotation_of(&t.camera)),
                    None => (cam.eye(), cam.rotation_deg()),
                };
                crate::ops::set_world_pose(&mut self.doc.scene, &path, eye, rotation);
            }
            Cmd::AlignViewToSelected => {
                let path = self
                    .doc
                    .sel
                    .active()
                    .cloned()
                    .ok_or("Align View to Selected needs a selected entity")?;
                let m = crate::ops::world_matrix(&self.doc.scene, &path)
                    .ok_or("the selection is gone")?;
                let at = m.transform_point(Vec3::ZERO);
                let ahead = m.transform_point(Vec3::new(0.0, 0.0, 1.0)) - at;
                let len = (ahead.x * ahead.x + ahead.y * ahead.y + ahead.z * ahead.z).sqrt();
                if len < 1e-6 {
                    return Err("the entity has no forward direction (zero scale)".into());
                }
                let dist = self.scene_view.cam.dist;
                self.scene_view.cam.look_from(at, at + ahead * (dist / len));
            }
            Cmd::LookThrough(None) => {
                self.doc.follow(None);
                self.scene_view.look_through(None);
            }
            Cmd::LookThrough(Some(camera)) => {
                // (The document may have just changed.)
                self.resolve_now();
                let own = self.scene_view.cam;
                let through = crate::carried::Through::new(&self.resolved, &camera, own);
                let through = through.ok_or_else(|| {
                    let why = crate::carried::no_camera(&self.doc.scene, &camera.0);
                    format!("nothing to look through: {why}")
                })?;
                self.run(Cmd::FocusTab(Tab::Scene), ctx)?;
                self.doc.follow(Some(camera.0));
                self.scene_view.look_through(Some(through));
            }
            Cmd::CameraToView => {
                if self.doc.is_prefab() {
                    return Err("a prefab has no game camera: go back to the scene".into());
                }
                let cam = self.scene_view.cam;
                let (eye, target) = (cam.eye(), cam.target);
                let c = &mut self.doc.scene.environment.camera;
                c.eye = [eye.x, eye.y, eye.z];
                c.target = [target.x, target.y, target.z];
                self.log.toast(
                    Level::Ok,
                    format!(
                        "{} the game camera now looks from the Scene view",
                        icon::VIDEO_CAMERA
                    ),
                );
            }
            Cmd::ViewToCamera => {
                let cam = self.doc.scene.environment.core_camera();
                self.scene_view.cam.look_from(cam.eye, cam.target);
            }
            Cmd::ResetLayout => self.dock = None,
            Cmd::Reveal(path) => open_with_system(&path)?,
            Cmd::CloseProject => self.leave(ctx, Leave::Launcher),
            Cmd::Quit => self.leave(ctx, Leave::Quit),
            Cmd::SaveAll => {
                self.save_all()?;
                self.log
                    .toast(Level::Ok, format!("{} everything saved", icon::FLOPPY_DISK));
            }
            Cmd::Rename => {
                if let Some(sel) = self.doc.sel.active().cloned() {
                    // Its row must be drawn to hold the field: open the
                    // groups above it.
                    self.open_ancestors(&sel);
                    self.start_rename(&sel);
                    self.focus_tab = Some(Tab::Hierarchy);
                }
            }
            Cmd::TogglePlay => {
                if self.game_view.play.is_some() {
                    self.stop_play_here();
                } else {
                    self.toggle_play(self.play_mode());
                }
            }
            Cmd::Export(out) => {
                let flat = self.doc.flat()?;
                let (code, mut warnings) = trino_scene::codegen::to_rust(&flat, &self.lib);
                // (Only `scene export` runs the stages that make them.)
                let resolved = trino_scene::resolve(&flat, &self.lib, 0.0);
                if resolved
                    .items
                    .iter()
                    .any(|i| i.art.as_ref().is_some_and(|a| a.foliage.is_some()))
                {
                    warnings.push(
                        "plants left out: export this scene with `cargo xtask scene export`".into(),
                    );
                }
                for w in warnings {
                    self.log.warn(w);
                }
                std::fs::write(&out, code).map_err(|e| e.to_string())?;
                self.log.toast(
                    Level::Ok,
                    format!("{} exported {}", icon::CODE, out.display()),
                );
            }
            Cmd::Save => self.save_doc(Saving::Asked)?,
            Cmd::Undo => {
                if self.doc.undo() {
                    self.log.info("undo");
                    self.turn_prefab();
                }
            }
            Cmd::Redo => {
                if self.doc.redo() {
                    self.log.info("redo");
                    self.turn_prefab();
                }
            }
        }
        Ok(())
    }

    /// Write pending material / fake-object edits (called once input settles).
    fn flush_pending(&mut self) {
        crate::surface_palette::commit(self);
        let mats: Vec<String> = self.pending_materials.drain().collect();
        for logical in &mats {
            if let Some(def) = self.lib.materials.get(logical).cloned() {
                let file = Library::material_file(Path::new(""), logical);
                if let Err(e) = self.write_echo(file, def.to_ron()) {
                    self.log.toast(Level::Error, e);
                }
            }
        }
        let proxies: Vec<(String, pipeline::Primitive)> = self.pending_proxies.drain().collect();
        for (logical, prim) in &proxies {
            let saved = self
                .project
                .models
                .get(logical)
                .map(|m| self.project.save_proxy(m, prim));
            if let Some(Err(e)) = saved {
                self.log.toast(Level::Error, e);
            }
        }
        if !mats.is_empty() || !proxies.is_empty() {
            self.thumb_rev += 1;
        }
        if std::mem::take(&mut self.mixer.dirty) {
            match self.mixer.to_text() {
                Ok(text) => {
                    let path = crate::audio::MixState::path(&self.project.assets_dir());
                    match self.write_echo(path, text) {
                        Ok(()) => {
                            self.mixer.exists = true;
                            self.mixer.error = None;
                        }
                        Err(e) => self.log.toast(Level::Error, e),
                    }
                }
                // Shown in the Mixer tab; the file keeps the last good mix.
                Err(e) => self.mixer.error = Some(e),
            }
        }
        if std::mem::take(&mut self.access.dirty) {
            let path = crate::access::AccessState::path(&self.project.root);
            match self.write_echo(path, self.access.to_text()) {
                Ok(()) => {
                    self.access.exists = true;
                    self.access.error = None;
                    // The checklist reads the file: run it on what was written.
                    self.access.stale();
                }
                Err(e) => self.log.toast(Level::Error, e),
            }
        }
        if std::mem::take(&mut self.shipping.dirty) {
            let path = crate::shipping::ShippingState::path(&self.project.root);
            let text = self.shipping.to_text();
            match self.write_echo(path, text) {
                Ok(()) => {
                    self.shipping.exists = true;
                    self.shipping.error = None;
                }
                Err(e) => self.log.toast(Level::Error, e),
            }
        }
        if std::mem::take(&mut self.quality.dirty) {
            match self.quality.to_text() {
                Ok(text) => {
                    let path = self.quality.path(&self.project.root);
                    match self.write_echo(path, text) {
                        Ok(()) => {
                            self.quality.exists = true;
                            self.quality.error = None;
                        }
                        Err(e) => self.log.toast(Level::Error, e),
                    }
                }
                // Shown in the Quality tab; the file keeps the last good table.
                Err(e) => self.quality.error = Some(e),
            }
        }
        if std::mem::take(&mut self.ui_screens.dirty)
            && let Some((path, text)) = self.ui_screens.to_text()
            && let Err(e) = self.write_echo(path, text)
        {
            self.log.toast(Level::Error, e);
        }
        // String tables edited in the Localization tab: written, then the
        // UI tab reads them (the watcher skips our own writes).
        if self.localization.has_writes() {
            let root = self.project.root.clone();
            for (path, text) in self.localization.take_writes(&root) {
                if let Err(e) = self.write_echo(path, text) {
                    self.log.toast(Level::Error, e);
                }
            }
            self.ui_screens.reload_langs(&root);
        }
        let effects: Vec<String> = self.pending_particles.drain().collect();
        for name in effects {
            if let Some(def) = self.particles.get(&name).cloned() {
                let assets = self.project.assets_dir();
                let file = pipeline::particles::def_file(&assets, &name);
                match pipeline::particles::save(&assets, &name, &def) {
                    Ok(_) => {
                        self.written.insert(file, def.to_ron());
                    }
                    Err(e) => self.log.toast(Level::Error, e),
                }
            }
        }
    }

    /// Whether `path` is a scene in front, parked under a prefab or in a
    /// tab.
    pub(crate) fn scene_is_open(&self, path: &Path) -> bool {
        (self.doc.path == path && !self.doc.is_prefab())
            || self.parked.as_ref().is_some_and(|d| d.path == path)
            || self.open_docs.iter().any(|d| d.path == path)
    }

    /// Can a new scene be written at `path`? Not over a file, nor over one an
    /// open level lists and has not written yet.
    fn is_free(&self, path: &Path) -> Result<(), String> {
        if path.exists() || self.scene_is_open(path) {
            return Err(format!("{} already exists", path.display()));
        }
        let mut docs = std::iter::once(&self.doc)
            .chain(&self.parked)
            .chain(&self.open_docs);
        match docs.find(|d| d.holds(path)) {
            Some(d) => Err(format!(
                "{} is a part of {}, not saved yet",
                path.display(),
                d.path.display()
            )),
            None => Ok(()),
        }
    }

    /// Bring `doc` to front: the scene that was there stays open in its
    /// tab, with its edits and its Scene view.
    pub(crate) fn show_scene(&mut self, doc: Doc) {
        self.unsaved_paint.remove(&doc.path);
        let old = std::mem::replace(&mut self.doc, doc);
        let leaving = old.path.clone();
        self.open_docs.push(old);
        self.swap_scene_view(&leaving);
        self.asset_sel = None;
        crate::scenes::remember(&self.project.root, &self.doc.path);
    }

    /// The Scene view changes scenes: the one left at `leaving` keeps its
    /// view for when its tab comes back, and the one in front gets its own
    /// (the game camera's, the first time it shows).
    fn swap_scene_view(&mut self, leaving: &Path) {
        // (Its own, not that of a camera it looked through.)
        self.scene_view.look_through(None);
        self.scene_cams
            .insert(leaving.to_path_buf(), self.scene_view.cam);
        match self.scene_cams.get(&self.doc.path) {
            Some(cam) => self.scene_view.cam = *cam,
            None => {
                let cam = self.doc.scene.environment.core_camera();
                self.scene_view.cam.look_from(cam.eye, cam.target);
            }
        }
    }

    /// Whether any open document has edits its file lacks.
    pub fn any_dirty(&self) -> bool {
        self.docs().any(Doc::dirty)
    }

    /// Write every open document that has unsaved edits. One that can not be
    /// does not hold back the others; the error is the last one's.
    pub fn save_all(&mut self) -> Result<(), String> {
        let unsaved = self.docs().filter(|d| d.dirty());
        let unsaved: Vec<PathBuf> = unsaved.map(|d| d.path.clone()).collect();
        let mut saved = Vec::new();
        let mut failed = None;
        // A file with edits in two documents is written by one of them: the
        // other would go over what this save has just written, and what it
        // is told of then is no answer. (One that wrote nothing holds back
        // no other.)
        let mut of: HashMap<PathBuf, PathBuf> = HashMap::new();
        for path in unsaved {
            // (Asked at its turn: what was written just now may have left it
            // nothing to write there.)
            let files = self.docs().find(|d| d.path == path).map(Doc::unsaved);
            let files = files.unwrap_or_default();
            let files = files.iter().map(|f| trino_scene::level::real_file(f));
            let files: Vec<PathBuf> = files.collect();
            let twice = files.iter().find_map(|f| Some((f, of.get(f)?)));
            let twice = twice.map(|(file, first)| {
                format!(
                    "{} not saved: {} has edits in it, and in {} too; save again to write \
                     these over those",
                    path.display(),
                    file.display(),
                    first.display()
                )
            });
            let did = match twice {
                Some(why) => Err(why),
                None => {
                    let mut wrote = Vec::new();
                    let did = match self.doc.path == path {
                        true => self.save_front(Saving::Asked, &mut wrote),
                        false => self.save_open(&path, Saving::Asked, &mut wrote),
                    };
                    let wrote = wrote.iter().map(|f| trino_scene::level::real_file(f));
                    of.extend(wrote.map(|f| (f, path.clone())));
                    did
                }
            };
            // (A scene is saved even when a paint file of it is not.)
            let did = did.and_then(|kept| {
                saved.push(path);
                kept.map_or(Ok(()), Err)
            });
            if let Err(e) = did
                && let Some(e) = failed.replace(e)
            {
                self.log.toast(Level::Error, e);
            }
        }
        if failed.is_none() {
            // (A stroke on an entity the scene names leaves it clean.)
            self.unsaved_paint.clear();
        }
        if !saved.is_empty() {
            self.check_files(saved);
        }
        self.keep_unsaved();
        self.flush_pending();
        failed.map_or(Ok(()), Err)
    }

    /// A save wrote these files: the watcher's news of them is no news, the
    /// project's command hears of each, what they lost is said, and another
    /// tab that has one of them follows.
    fn note_written(&mut self, written: Vec<Written>) {
        for w in written {
            self.written.insert(w.file.clone(), w.text.to_string());
            self.after_save.saved(&w.file);
            self.warn_lost(&w.file, &w.lost);
            self.external_doc_change(&w.file);
        }
    }

    /// Save the open document at `path`, in front or not, with all that goes
    /// with it wherever it is. The files written go in `wrote`, those of a
    /// save that ended in the middle too. `Ok(Some(why))`: saved, but for a
    /// paint file.
    fn save_open(
        &mut self,
        path: &Path,
        by: Saving,
        wrote: &mut Vec<PathBuf>,
    ) -> Result<Option<String>, String> {
        let kept = self.write_kept_paint(path);
        // (Not `open_doc`: the library is written while the document is read.)
        let others = self.parked.iter_mut().chain(&mut self.open_docs);
        let mut open = std::iter::once(&mut self.doc).chain(others);
        let doc = open.find(|d| d.path == path);
        let doc = doc.ok_or_else(|| format!("{} is not open", path.display()))?;
        let written = match doc.save(by) {
            Ok(written) => written,
            Err(e) => {
                // (What is on disk is heard of as after any save.)
                let half = std::mem::take(&mut doc.half);
                wrote.extend(half.iter().map(|w| w.file.clone()));
                self.note_written(half);
                return Err(e);
            }
        };
        let never = doc.never_saved();
        if let DocKind::Prefab { logical, .. } = &doc.kind
            && let Some(prefab) = doc.prefab_in()
        {
            // (With the variants that come from it.)
            self.lib.insert_prefab(logical.clone(), prefab);
        }
        for why in never {
            self.log.toast(Level::Warn, format!("not saved: {why}"));
        }
        wrote.extend(written.iter().map(|w| w.file.clone()));
        self.note_written(written);
        self.unsaved_paint.remove(path);
        Ok(kept)
    }

    /// Save the document in front.
    pub fn save_doc(&mut self, by: Saving) -> Result<(), String> {
        let kept = self.save_front(by, &mut Vec::new())?;
        kept.map_or(Ok(()), Err)
    }

    /// [`save_doc`](Self::save_doc) for a step that needs the scene's file and
    /// no paint: a paint file that stays unwritten is only said.
    fn save_scene(&mut self, by: Saving) -> Result<(), String> {
        if let Some(why) = self.save_front(by, &mut Vec::new())? {
            self.log.toast(Level::Error, why);
        }
        Ok(())
    }

    /// [`save_doc`](Self::save_doc), the files written going in `wrote`.
    fn save_front(
        &mut self,
        by: Saving,
        wrote: &mut Vec<PathBuf>,
    ) -> Result<Option<String>, String> {
        let path = self.doc.path.clone();
        let kept = self.save_open(&path, by, wrote)?;
        let files: Vec<String> = wrote.iter().map(|f| f.display().to_string()).collect();
        let said = match files.is_empty() {
            true if kept.is_some() => None,
            true => Some(format!(
                "{} {} has nothing to save",
                icon::FLOPPY_DISK,
                self.doc.title()
            )),
            false => Some(format!("{} saved {}", icon::FLOPPY_DISK, files.join(", "))),
        };
        if let Some(said) = said {
            self.log.toast(Level::Ok, said);
        }
        self.check_saved();
        self.keep_unsaved();
        Ok(kept)
    }

    /// Keep the edits no file has, now (a save has just made them fewer, a
    /// recovery more).
    pub fn keep_unsaved(&mut self) {
        if let Some(keep) = &mut self.autosave {
            let others = self.parked.iter().chain(&self.open_docs);
            keep.look(std::iter::once(&self.doc).chain(others));
        }
    }

    /// Ask the window for the clipboard: its text comes as a paste, in a
    /// frame soon after, and nothing comes when it has none.
    fn ask_for_clipboard(&mut self, ctx: &egui::Context, to: PasteTo) {
        self.pasting = Some((to, ctx.cumulative_pass_nr()));
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        ctx.request_repaint();
    }

    fn copy(&mut self, ctx: &egui::Context, paths: &[Vec<usize>]) -> Result<(), String> {
        let clip = Clip::of(&self.doc.scene, paths, self.doc.refs(), &self.lib);
        if clip.entities.is_empty() {
            return Err("nothing selected".into());
        }
        ctx.copy_text(clip.to_ron());
        let what = named(&clip.entities);
        self.log
            .toast(Level::Ok, format!("{} copied {what} as RON", icon::COPY));
        Ok(())
    }

    /// Copies of entities, each beside its own and `dx` along X from it.
    fn duplicate(&mut self, mut paths: Vec<Vec<usize>>, dx: f32) -> Result<(), String> {
        if self.doc.is_prefab() {
            paths.retain(|p| !self.doc.is_root(p));
            if paths.is_empty() {
                return Err("duplicate the prefab's children, not its root".into());
            }
        }
        let refs = self.doc.refs();
        let aside = |e: &mut Entity| e.transform.pos[0] += dx;
        let new = (self.doc.scene).duplicate(&paths, refs, &self.lib, aside);
        if new.is_empty() {
            return Err("nothing to duplicate".into());
        }
        self.doc.select_many(new);
        Ok(())
    }

    /// Take entities to a place among the children of `to`.
    pub(crate) fn move_to(
        &mut self,
        paths: Vec<Vec<usize>>,
        to: Option<Vec<usize>>,
        at: usize,
    ) -> Result<(), String> {
        if self.doc.is_prefab() && (to.is_none() || paths.iter().any(|p| self.doc.is_root(p))) {
            return Err("a prefab has a single root".into());
        }
        // The active entity stays the active one.
        let active = self.doc.sel.active().map(Vec::as_slice).unwrap_or_default();
        let active = top_level(&paths).iter().position(|p| p == active);
        self.follow(Reshape::Move {
            paths: &paths,
            parent: to.as_deref(),
            at,
        })?;
        let new = self.doc.scene.move_to(&paths, to.as_deref(), at);
        let mut new = new.ok_or("cannot move an entity into itself")?;
        if new.is_empty() {
            return Err("nothing to move: it is not there any more".into());
        }
        if let Some(active) = active.filter(|a| *a < new.len()) {
            new[..=active].rotate_right(1);
        }
        self.doc.select_many(new);
        Ok(())
    }

    fn handle_paste(&mut self, ctx: &egui::Context) {
        // Edit › Paste asks the window for the clipboard. A real
        // Ctrl+V arrives as the Paste event itself, with no key to match:
        // outside a text field, a dialog or a flight it is an entity for
        // the scene.
        let flying = self.scene_view.flying() && ctx.input(|i| i.pointer.secondary_down());
        // (Play here: the keyboard is the game's.)
        let typed = !ctx.egui_wants_keyboard_input()
            && !flying
            && self.closing.is_none()
            && self.left.is_empty()
            && self.dialog.is_none()
            && self.palette.is_none()
            && self.game_view.play.is_none();
        if self.pasting.is_none() && !typed {
            return;
        }
        let pasted = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Paste(t) => Some(t.clone()),
                _ => None,
            })
        });
        // (A paste that never came is not waited for: the next Ctrl+V is one
        // of its own.)
        if pasted.is_none()
            && let Some((_, asked)) = &self.pasting
        {
            ctx.request_repaint();
            if ctx.cumulative_pass_nr() > asked + PASTE_WAIT {
                self.pasting = None;
                let says = "nothing to paste: the clipboard has no text";
                self.log.toast(Level::Warn, says);
            }
        }
        if let Some(text) = pasted {
            if let Some((PasteTo::Values(part, selection), _)) = self.pasting.take() {
                if selection == self.doc.sel.rev() {
                    let frame = ctx.cumulative_frame_nr();
                    self.with_parts(frame, false, |app| app.paste_values(&part, &text));
                } else {
                    let says = "nothing was pasted: the selection is another one now";
                    self.log.toast(Level::Warn, says);
                }
                return;
            }
            match Clip::from_ron(&text) {
                Ok(clip) => self.cmds.push(Cmd::PasteEntities(Box::new(clip))),
                Err(e) => self.log.toast(
                    Level::Warn,
                    format!("clipboard is not an entity (RON): {e}"),
                ),
            }
        }
    }

    /// The clipboard's `text` onto `part` of the entities selected.
    fn paste_values(&mut self, part: &crate::multi::clip::Part, text: &str) {
        let paths = self.doc.selection();
        let at = |e: &Vec<usize>| Some((e.clone(), self.doc.scene.get(e)?.clone()));
        let was: Vec<_> = match self.doc.is_prefab() {
            true => paths.iter().filter_map(at).collect(),
            false => Vec::new(),
        };
        let schema = self.lib.props_schema.as_ref();
        let pasted = crate::multi::clip::paste(&mut self.doc.scene, &paths, part, text, schema);
        // (A prefab pasted may be one the document is in.)
        let now = was
            .iter()
            .filter_map(|(p, _)| self.doc.scene.get(p).cloned());
        if let Err(why) = self.no_circle(&now.collect::<Vec<_>>()) {
            for (path, was) in was {
                if let Some(e) = self.doc.scene.get_mut(&path) {
                    *e = was;
                }
            }
            return self.log.toast(Level::Error, why);
        }
        let (level, says) = match pasted {
            Ok(p) => (
                if p.refused.is_empty() {
                    Level::Ok
                } else {
                    Level::Warn
                },
                p.says(part),
            ),
            Err(why) => (Level::Warn, why),
        };
        self.log.toast(level, says);
    }

    // ------------------------------------------------------------- chrome --

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        // Unity's order: File, Edit, Assets, GameObject, Window, Help (View
        // holds what Unity keeps on the Scene view's own toolbar).
        let item = |ui: &mut egui::Ui, on: bool, glyph: &str, label: &str, keys: &str| {
            let mut b = egui::Button::new(format!("{glyph}  {label}"));
            if !keys.is_empty() {
                b = b.shortcut_text(keys);
            }
            ui.add_enabled(on, b).clicked()
        };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(
                RichText::new(format!("{} Trino", icon::CUBE))
                    .family(theme::bold())
                    .color(c::ACCENT_TEXT),
            );
            ui.add_space(6.0);
            let scene_doc = !self.doc.is_prefab();
            ui.menu_button("File", |ui| {
                ui.set_min_width(230.0);
                if item(ui, true, icon::FILE_PLUS, "New Scene…", "Ctrl+N") {
                    self.cmds.push(Cmd::Open(Dialog::new_scene()));
                }
                if item(ui, true, icon::FOLDER_OPEN, "Open Scene…", "Ctrl+O") {
                    self.cmds.push(Cmd::PickScene);
                }
                ui.menu_button(format!("{}  Scenes in This Project", icon::LIST), |ui| {
                    let scenes = crate::scenes::list_cached(&self.project.root);
                    egui::ScrollArea::vertical()
                        .max_height(360.0)
                        .show(ui, |ui| {
                            for s in &scenes {
                                if ui.button(s.display().to_string()).clicked() {
                                    self.cmds.push(Cmd::OpenScene(s.clone()));
                                }
                            }
                            if scenes.is_empty() {
                                ui.label(RichText::new("none yet").color(c::TEXT_FAINT));
                            }
                        });
                });
                ui.separator();
                if item(ui, true, icon::FLOPPY_DISK, "Save", "Ctrl+S") {
                    self.cmds.push(Cmd::Save);
                }
                if item(
                    ui,
                    scene_doc,
                    icon::FLOPPY_DISK_BACK,
                    "Save As…",
                    "Ctrl+Shift+S",
                ) {
                    self.cmds
                        .push(Cmd::Open(Dialog::save_scene_as(&self.doc.scene.name)));
                }
                if item(ui, scene_doc, icon::FILE_PLUS, "Add File to Level…", "") {
                    self.cmds.push(Cmd::Open(Dialog::new_part()));
                }
                if item(ui, self.any_dirty(), icon::FLOPPY_DISK, "Save All", "") {
                    self.cmds.push(Cmd::SaveAll);
                }
                if ui
                    .add_enabled(
                        self.doc.path.is_file(),
                        egui::Button::new(format!("{}  Revert", icon::ARROWS_CLOCKWISE)),
                    )
                    .on_hover_text(
                        "Load the file again: unsaved edits go (Ctrl+Z brings them back)",
                    )
                    .clicked()
                {
                    self.cmds.push(Cmd::Revert);
                }
                self.after_save.menu(&self.project.root, ui, &mut self.log);
                ui.separator();
                ui.menu_button(format!("{}  Build", icon::PACKAGE), |ui| {
                    if ui
                        .button(format!("{}  Run in Browser", icon::GLOBE))
                        .on_hover_text("cargo xtask run web")
                        .clicked()
                    {
                        self.cmds.push(Cmd::RunInBrowser);
                    }
                    if ui
                        .button(format!("{}  Export Web Package", icon::EXPORT))
                        .on_hover_text("cargo xtask build web --release --out dist/web")
                        .clicked()
                    {
                        self.cmds
                            .push(Cmd::ExportWeb(self.project.root.join("dist/web")));
                    }
                    if ui
                        .button(format!("{}  Packaging…", icon::TROPHY))
                        .on_hover_text("The Project tab: PC packages, Steam, itch.io")
                        .clicked()
                    {
                        self.cmds.push(Cmd::FocusTab(Tab::Project));
                    }
                });
                if item(ui, scene_doc, icon::CODE, "Export Scene to Game Code…", "") {
                    self.cmds
                        .push(Cmd::Open(Dialog::export(&self.doc.scene.name)));
                }
                ui.separator();
                if ui
                    .button(format!("{}  Open Project…", icon::HOUSE))
                    .on_hover_text("Back to the project launcher")
                    .clicked()
                {
                    self.cmds.push(Cmd::CloseProject);
                }
                if item(ui, true, icon::SIGN_OUT, "Exit", "") {
                    self.cmds.push(Cmd::Quit);
                }
            });
            ui.menu_button("Edit", |ui| {
                ui.set_min_width(230.0);
                if item(
                    ui,
                    self.doc.can_undo(),
                    icon::ARROW_U_UP_LEFT,
                    "Undo",
                    "Ctrl+Z",
                ) {
                    self.cmds.push(Cmd::Undo);
                }
                if item(
                    ui,
                    self.doc.can_redo(),
                    icon::ARROW_U_UP_RIGHT,
                    "Redo",
                    "Ctrl+Y",
                ) {
                    self.cmds.push(Cmd::Redo);
                }
                ui.separator();
                if item(ui, true, icon::SELECTION_ALL, "Select All", "Ctrl+A") {
                    self.cmds.push(Cmd::SelectAll);
                }
                let sel = self.doc.sel.active().cloned();
                if item(
                    ui,
                    sel.is_some() || self.asset_sel.is_some(),
                    icon::SELECTION,
                    "Deselect All",
                    "Shift+D",
                ) {
                    self.cmds.push(Cmd::Select(None));
                }
                let (glyph, keys) = (icon::TREE_STRUCTURE, "Shift+C");
                if item(ui, sel.is_some(), glyph, "Select Children", keys) {
                    self.cmds.push(Cmd::SelectChildren);
                }
                let searching = !self.hierarchy_filter.trim().is_empty();
                let glyph = icon::MAGNIFYING_GLASS;
                if item(ui, searching, glyph, "Select All Matching", "") {
                    self.cmds.push(Cmd::SelectMatching);
                }
                ui.separator();
                if item(ui, sel.is_some(), icon::CODE, "Copy as RON", "Ctrl+C") {
                    self.cmds.push(Cmd::CopySelection);
                }
                if item(ui, sel.is_some(), icon::SCISSORS, "Cut", "Ctrl+X") {
                    self.cmds.push(Cmd::CopySelection);
                    self.cmds.push(Cmd::DeleteSelection);
                }
                if item(ui, true, icon::DOWNLOAD_SIMPLE, "Paste", "Ctrl+V") {
                    self.cmds.push(Cmd::Paste);
                }
                if item(ui, sel.is_some(), icon::COPY, "Duplicate", "Ctrl+D") {
                    self.cmds.push(Cmd::DuplicateSelection);
                }
                let keys = "Ctrl+Shift+D";
                if item(
                    ui,
                    sel.is_some(),
                    icon::COPY_SIMPLE,
                    "Duplicate in Place",
                    keys,
                ) {
                    self.cmds.push(Cmd::DuplicateInPlace);
                }
                if item(ui, sel.is_some(), icon::PENCIL_SIMPLE, "Rename", "F2") {
                    self.cmds.push(Cmd::Rename);
                }
                if item(ui, sel.is_some(), icon::TRASH, "Delete", "Del") {
                    self.cmds.push(Cmd::DeleteSelection);
                }
                ui.separator();
                if item(ui, sel.is_some(), icon::CROSSHAIR, "Frame Selected", "F") {
                    self.cmds.push(Cmd::Focus(sel.clone().unwrap()));
                }
                ui.separator();
                let playing = self.play.is_some() || self.game_view.play.is_some();
                if item(
                    ui,
                    true,
                    if playing { icon::STOP } else { icon::PLAY },
                    if playing { "Stop" } else { "Play" },
                    "Ctrl+P",
                ) {
                    self.cmds.push(Cmd::TogglePlay);
                }
                if item(
                    ui,
                    !playing,
                    icon::PLAY_CIRCLE,
                    "Play Here (Game view)",
                    "Ctrl+Shift+P",
                ) {
                    self.cmds.push(Cmd::PlayHere);
                }
                let can = self.play_takes_pause().is_ok();
                let pause = if self.play_paused() { "Go On" } else { "Pause" };
                if item(ui, can, icon::PAUSE, pause, "F9") {
                    self.cmds.push(Cmd::PausePlay);
                }
                if item(ui, can, icon::SKIP_FORWARD, "Play One Step", "F10") {
                    self.cmds.push(Cmd::StepPlay);
                }
                ui.separator();
                if ui
                    .button(format!("{}  Scene Settings", icon::SUN))
                    .on_hover_text(
                        "Background, light, fog, the game camera, shadows, post-processing: \
                         the Inspector with nothing selected",
                    )
                    .clicked()
                {
                    self.cmds.push(Cmd::SceneSettings);
                }
                if item(ui, true, icon::GEAR, "Project Settings", "") {
                    self.cmds.push(Cmd::FocusTab(Tab::Project));
                }
                if item(ui, true, icon::COMMAND, "Command Palette", "Ctrl+K") {
                    self.palette = Some(String::new());
                }
                if item(ui, true, icon::KEYBOARD, "Shortcuts…", "F1") {
                    self.show_shortcuts = true;
                }
            });
            ui.menu_button("Assets", |ui| {
                ui.set_min_width(230.0);
                ui.menu_button(format!("{}  Create", icon::PLUS), |ui| {
                    if ui
                        .button(format!("{}  Scene…", icon::CUBE_TRANSPARENT))
                        .clicked()
                    {
                        self.cmds.push(Cmd::Open(Dialog::new_scene()));
                    }
                    if ui.button(format!("{}  Material…", icon::PALETTE)).clicked() {
                        self.cmds.push(Cmd::Open(Dialog::new_material("")));
                    }
                    if ui
                        .button(format!("{}  Fake Object…  (Shift+A)", icon::GHOST))
                        .clicked()
                    {
                        self.cmds
                            .push(Cmd::Open(Dialog::fake_object(&self.project)));
                    }
                    let sel = self.doc.sel.active().cloned();
                    if ui
                        .add_enabled(
                            sel.is_some() && scene_doc,
                            egui::Button::new(format!("{}  Prefab from Selection…", icon::PACKAGE)),
                        )
                        .clicked()
                    {
                        let path = sel.unwrap();
                        let name = self
                            .doc
                            .scene
                            .get(&path)
                            .map(|e| e.name.clone())
                            .unwrap_or_default();
                        self.cmds.push(Cmd::Open(Dialog::make_prefab(path, &name)));
                    }
                });
                ui.label(
                    RichText::new("Import: drop .glb, .gltf or .png files on the window")
                        .size(11.5)
                        .color(c::TEXT_FAINT),
                );
                ui.separator();
                if ui
                    .button(format!("{}  Show in File Manager", icon::FOLDER_OPEN))
                    .clicked()
                {
                    let dir = std::path::absolute(self.project.assets_dir())
                        .unwrap_or_else(|_| self.project.assets_dir());
                    self.cmds.push(Cmd::Reveal(dir));
                }
                if ui
                    .button(format!("{}  Assets Window", icon::FOLDER))
                    .clicked()
                {
                    self.cmds.push(Cmd::FocusTab(Tab::Assets));
                }
                ui.separator();
                if ui
                    .button(format!("{}  Reimport All", icon::ARROWS_CLOCKWISE))
                    .on_hover_text(
                        "Bake every asset again. Opening a project bakes only when a \
                         file the bake reads changed since the last one",
                    )
                    .clicked()
                {
                    self.cmds.push(Cmd::ReimportAll);
                }
            });
            ui.menu_button("GameObject", |ui| {
                ui.set_min_width(230.0);
                let sel = self.doc.sel.active().cloned();
                if item(ui, true, icon::MAP_PIN, "Create Empty", "Ctrl+Shift+N") {
                    self.cmds.push(Cmd::CreateEmpty(false));
                }
                if item(
                    ui,
                    sel.is_some(),
                    icon::MAP_PIN,
                    "Create Empty Child",
                    "Alt+Shift+N",
                ) {
                    self.cmds.push(Cmd::CreateEmpty(true));
                }
                ui.menu_button(format!("{}  Create", icon::PLUS), |ui| {
                    crate::panels::hierarchy::create_menu(self, ui, None);
                });
                if item(
                    ui,
                    sel.is_some(),
                    icon::CUBE_TRANSPARENT,
                    "Wrap Selection in a Cell",
                    "",
                ) {
                    self.cmds.push(Cmd::WrapInCell);
                }
                ui.separator();
                if item(
                    ui,
                    sel.is_some(),
                    icon::ARROWS_OUT_CARDINAL,
                    "Move To View",
                    "Ctrl+Alt+F",
                ) {
                    self.cmds.push(Cmd::MoveToView);
                }
                let replace = "Replace With Prefab…";
                if item(ui, sel.is_some(), icon::SWAP, replace, "") {
                    let dialog = Dialog::replace_with(self.doc.selection());
                    self.cmds.push(Cmd::Open(dialog));
                }
                if item(
                    ui,
                    sel.is_some(),
                    icon::VIDEO_CAMERA,
                    "Align With View",
                    "Ctrl+Shift+F",
                ) {
                    self.cmds.push(Cmd::AlignWithView);
                }
                if item(ui, sel.is_some(), icon::EYE, "Align View to Selected", "") {
                    self.cmds.push(Cmd::AlignViewToSelected);
                }
                ui.separator();
                ui.menu_button(format!("{}  Game Camera", icon::CAMERA), |ui| {
                    if ui
                        .add_enabled(
                            scene_doc,
                            egui::Button::new(format!("{}  Align With View", icon::VIDEO_CAMERA)),
                        )
                        .on_hover_text(
                            "The scene's camera (Scene Settings) takes the Scene view's \
                             eye and pivot: what you see is what the game shows",
                        )
                        .clicked()
                    {
                        self.cmds.push(Cmd::CameraToView);
                    }
                    if ui
                        .button(format!("{}  Look Through", icon::EYE))
                        .on_hover_text("The Scene view goes to the game camera")
                        .clicked()
                    {
                        self.cmds.push(Cmd::ViewToCamera);
                    }
                });
                ui.menu_button(format!("{}  Arrange", icon::ALIGN_LEFT), |ui| {
                    self.arrange_menu(ui)
                });
            });
            ui.menu_button("Window", |ui| {
                ui.set_min_width(200.0);
                ui.menu_button(format!("{}  Layouts", icon::LAYOUT), |ui| {
                    if ui.button("Default").clicked() {
                        self.cmds.push(Cmd::ResetLayout);
                    }
                });
                ui.separator();
                for tab in Tab::ALL.into_iter().filter(|t| t.offered()) {
                    if ui.button(tab.title()).clicked() {
                        self.cmds.push(Cmd::FocusTab(tab));
                    }
                }
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.scene_view.show_grid, "Grid");
                ui.checkbox(&mut self.scene_view.choice.level_lights, "Level lights (L)");
                ui.checkbox(&mut self.doors.all, "Preview doors open");
                ui.checkbox(
                    &mut self.scene_view.choice.pins,
                    "Pins of empty entities (I)",
                );
                ui.checkbox(&mut self.scene_view.choice.clusters, "Merged clusters");
                ui.checkbox(&mut self.animate, "Preview animations");
                ui.add_enabled(
                    self.animate,
                    egui::Checkbox::new(&mut self.effects, "Preview particle effects"),
                );
                ui.checkbox(&mut self.scene_view.cam.ortho, "Orthographic (5)");
                if ui
                    .checkbox(&mut self.scene_view.brush.on, "Paint brush (B)")
                    .clicked()
                {
                    self.scene_view.hand = false;
                }
                if self.scene_view.tools.menu(ui, self.scene_view.gizmo) {
                    self.save_snap_steps();
                }
                ui.menu_button("Surface view", |ui| {
                    self.scene_view.surface_menu(ui);
                });
                ui.menu_button("Surface view in the Game view", |ui| {
                    self.game_view.surface_menu(ui);
                });
                ui.menu_button("Ambient occlusion", |ui| {
                    crate::viewport::ao_menu(ui, &mut self.scene_view.ao_view);
                });
                ui.menu_button("Shadow view", |ui| {
                    crate::viewport::shadow_menu(ui, &mut self.scene_view.shadow_view);
                });
                ui.menu_button("Post-processing view", |ui| {
                    crate::viewport::post_menu(ui, &mut self.scene_view.post_view);
                    ui.label(
                        RichText::new(if self.scene_view.stats.post {
                            "Drawn in the Scene view"
                        } else {
                            "Not drawn: the scene has none, it is off, or the profile bakes it"
                        })
                        .size(11.0),
                    );
                });
                ui.checkbox(&mut self.scene_view.show_convergence, "Convergence plane")
                    .on_hover_text(
                        "The stereo 3D's zero-parallax plane in front of the game camera \
                         (scenes with environment.stereo, or the Game view's preview on)",
                    );
                ui.menu_button("Accessibility simulation", |ui| {
                    crate::panels::access::simulation_menu(ui, &mut self.access.preview);
                });
                ui.separator();
                if ui
                    .button(format!("{}  Keyboard shortcuts", icon::INFO))
                    .clicked()
                {
                    self.show_shortcuts = true;
                }
            });
            ui.menu_button("Help", |ui| {
                ui.set_min_width(230.0);
                if ui
                    .button(format!("{}  Coming from Unity", icon::BOOK_OPEN))
                    .on_hover_text("Where each Unity window, key and concept is in Trino")
                    .clicked()
                {
                    self.show_unity = true;
                }
                if item(ui, true, icon::KEYBOARD, "Keyboard Shortcuts", "F1") {
                    self.show_shortcuts = true;
                }
                if ui
                    .button(format!("{}  Documentation", icon::BOOKS))
                    .on_hover_text("docs/README.md in the engine's folder")
                    .clicked()
                {
                    self.cmds
                        .push(Cmd::Reveal(engine_dir().join("docs/README.md")));
                }
                ui.separator();
                crate::update::menu(self, ui);
                ui.separator();
                ui.label(
                    RichText::new(format!("Trino {}", crate::update::version()))
                        .color(c::TEXT_WEAK),
                );
                ui.label(
                    RichText::new("AGENTS.md documents every file format.").color(c::TEXT_WEAK),
                );
            });
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            // Play / Stop.
            let playing =
                self.play.is_some() || self.game_view.play.is_some() || self.play_waits.is_some();
            let game = self.game_command();
            let t = ui
                .ctx()
                .animate_bool_with_time(egui::Id::new("play-anim"), playing, 0.25);
            let (glyph, label, color) = if playing {
                (icon::STOP, "Stop", c::ERROR)
            } else {
                (icon::PLAY, "Play", c::PLAY)
            };
            let fill = theme::mix(c::BG2, color.gamma_multiply(0.25), t.max(0.35));
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(format!("{glyph}  {label}"))
                            .color(color)
                            .family(theme::bold()),
                    )
                    .fill(fill)
                    .stroke(Stroke::new(1.0, color.gamma_multiply(0.6)))
                    .min_size(Vec2::new(84.0, 28.0)),
                )
                .on_hover_text(if playing {
                    "Stop (Ctrl+P)".to_string()
                } else {
                    self.play_hint(&game)
                })
                .clicked()
            {
                if self.game_view.play.is_some() {
                    self.stop_play_here();
                } else {
                    self.toggle_play(self.play_mode());
                }
            }
            if playing {
                self.pause_buttons(ui);
            }
            if !playing {
                let mode = self.play_mode();
                let mark = |m| if m == mode { "  (the Play button)" } else { "" };
                ui.menu_button(RichText::new(icon::CARET_DOWN).color(c::TEXT_WEAK), |ui| {
                    if ui
                        .button(format!(
                            "{}  Play here (in the Game view){}",
                            icon::PLAY_CIRCLE,
                            mark(PlayMode::Here)
                        ))
                        .on_hover_text(
                            "Run this scene inside the editor — unsaved edits included. \
                             Tags drive it: `player` walks (WASD/arrows, Space jumps), \
                             `coin` collects, `goal` wins (Ctrl+Shift+P)",
                        )
                        .clicked()
                    {
                        self.pick_play(PlayMode::Here);
                        self.start_play_here();
                    }
                    ui.checkbox(
                        &mut self.simulate_controller,
                        format!("{}  Simulate controller", icon::PERSON_SIMPLE_WALK),
                    )
                    .on_hover_text(
                        "Play here walks the `player` with the engine's character \
                         controller (steps, slopes, one-way, mesh colliders) and draws its \
                         debug overlay: ground normal, step probe, body (TRINO_EDITOR_PHYSICS=sim)",
                    );
                    let cells = crate::viewport::cell_physics(&self.resolved);
                    if cells.keys().any(|&c| c != trino_core::vis::NO_CELL) {
                        ui.menu_button(format!("{}  Physics cells", icon::BOUNDING_BOX), |ui| {
                            ui.label("Loaded (what queries and the Scene view take part)");
                            for (&cell, [s, t, m]) in &cells {
                                if cell == trino_core::vis::NO_CELL {
                                    continue;
                                }
                                let mut on = crate::viewport::cell_loaded(self.physics_cells, cell);
                                if ui
                                    .checkbox(
                                        &mut on,
                                        format!(
                                            "Cell {cell}: {s} solids, {t} triggers, {m} meshes"
                                        ),
                                    )
                                    .changed()
                                {
                                    self.physics_cells ^= 1u64 << cell;
                                }
                            }
                            if ui.button("All loaded").clicked() {
                                self.physics_cells = u64::MAX;
                            }
                        });
                    }
                    if ui
                        .add_enabled(
                            !self.doc.is_prefab(),
                            egui::Button::new(format!(
                                "{}  Play this scene{}",
                                icon::CUBE_TRANSPARENT,
                                mark(PlayMode::Scene)
                            )),
                        )
                        .on_hover_text(
                            "The open scene in the engine's scene player, in its own window: \
                             it live-reloads as you edit",
                        )
                        .clicked()
                    {
                        self.pick_play(PlayMode::Scene);
                        self.toggle_play(PlayMode::Scene);
                    }
                    if self.has_game {
                        self.play_game_here_menu(ui, &game, mark(PlayMode::GameHere));
                    }
                    if ui
                        .add_enabled(
                            game.is_ok(),
                            egui::Button::new(format!(
                                "{}  Play the game ({}){}",
                                icon::GAME_CONTROLLER,
                                game.as_ref().map_or("no PC crate", |g| g.label.as_str()),
                                mark(PlayMode::Game)
                            )),
                        )
                        .on_hover_text(match &game {
                            Ok(g) => format!("cargo {}, in the project's folder", g.args.join(" ")),
                            Err(_) => String::new(),
                        })
                        .on_disabled_hover_text(game.as_ref().err().cloned().unwrap_or_default())
                        .clicked()
                    {
                        self.pick_play(PlayMode::Game);
                        self.toggle_play(PlayMode::Game);
                    }
                    ui.separator();
                    if ui
                        .button(format!("{}  Run in Browser", icon::GLOBE))
                        .on_hover_text(
                            "Build for the Web (WebGPU / WebGL2), serve it on 127.0.0.1 and \
                             open the browser — cargo xtask run web",
                        )
                        .clicked()
                    {
                        self.cmds.push(Cmd::RunInBrowser);
                    }
                    if ui
                        .button(format!("{}  Export Web Package", icon::EXPORT))
                        .on_hover_text(
                            "A ready-to-deploy folder (index.html, trino.js, trino.wasm, \
                             assets/) in dist/web — cargo xtask build web --release --out \
                             dist/web",
                        )
                        .clicked()
                    {
                        self.cmds
                            .push(Cmd::ExportWeb(self.project.root.join("dist/web")));
                    }
                });
            }
            if playing {
                let pulse = (self.time() * 3.0).sin() * 0.5 + 0.5;
                // cargo compiles before the window opens: say so, or a
                // first Play looks like nothing happened.
                let building = self.play.as_ref().is_some_and(|p| p.building);
                let (glyph, state, color) = if self.play_waits.is_some() {
                    (icon::FLOPPY_DISK, "after the save", c::WARN)
                } else if building {
                    (icon::HAMMER, "building", c::WARN)
                } else if self.play_paused() {
                    (icon::PAUSE, "paused", c::WARN)
                } else {
                    (icon::LIGHTNING, "running", c::PLAY)
                };
                theme::pill(
                    ui,
                    &format!("{glyph} {state}"),
                    color,
                    color.gamma_multiply(0.12 + 0.1 * pulse),
                );
                ui.ctx().request_repaint();
            }
            ui.separator();
            if theme::icon_button(ui, icon::ARROW_U_UP_LEFT, "Undo (Ctrl+Z)").clicked() {
                self.cmds.push(Cmd::Undo);
            }
            if theme::icon_button(ui, icon::ARROW_U_UP_RIGHT, "Redo (Ctrl+Y)").clicked() {
                self.cmds.push(Cmd::Redo);
            }
            if theme::icon_button(ui, icon::FLOPPY_DISK, "Save (Ctrl+S)").clicked() {
                self.cmds.push(Cmd::Save);
            }
            ui.separator();
            // Breadcrumb: Scene › prefab.
            match &self.doc.kind {
                DocKind::Scene => {
                    ui.label(RichText::new(icon::CUBE_TRANSPARENT).color(c::TEXT_WEAK));
                    ui.label(RichText::new(&self.doc.scene.name).family(theme::bold()));
                }
                DocKind::Prefab { logical, .. } => {
                    let parked = self
                        .parked
                        .as_ref()
                        .map(|d| d.scene.name.clone())
                        .unwrap_or_default();
                    if ui
                        .add(
                            egui::Button::new(format!("{}  {parked}", icon::CARET_LEFT))
                                .frame_when_inactive(false),
                        )
                        .on_hover_text("Back to the scene (saves the prefab)")
                        .clicked()
                    {
                        self.cmds.push(Cmd::ExitPrefab);
                    }
                    ui.label(RichText::new(icon::CARET_RIGHT).color(c::TEXT_FAINT));
                    theme::pill(
                        ui,
                        &format!("{} {logical}", icon::PACKAGE),
                        c::PREFAB,
                        c::PREFAB.gamma_multiply(0.15),
                    );
                    let base = self.doc.prefab_in().and_then(|p| p.base);
                    if let Some(base) = base {
                        let of = format!("a variant of {}", base.path);
                        ui.label(RichText::new(of).size(12.0).color(c::TEXT_FAINT));
                    }
                }
            }
            let dirty = self.doc.dirty();
            let t = ui
                .ctx()
                .animate_bool_with_time(egui::Id::new("dirty-dot"), dirty, 0.3);
            if t > 0.01 {
                ui.label(RichText::new("●").color(c::WARN.gamma_multiply(t)))
                    .on_hover_text("Unsaved changes");
            }
            // Other open scenes (tabs): click to switch, × to close. As many
            // as the bar has room for; the rest wait in a menu (a project
            // with dozens of scenes open ran off the window).
            let tab_label = |d: &Doc| {
                format!(
                    "{} {}{}",
                    icon::CUBE_TRANSPARENT,
                    d.scene.name,
                    if d.dirty() { " ●" } else { "" }
                )
            };
            let shown = {
                let font = egui::TextStyle::Button.resolve(ui.style());
                let pad = ui.spacing().button_padding.x * 2.0;
                let gap = ui.spacing().item_spacing.x;
                let width = |text: &str, font: &egui::FontId| {
                    ui.painter()
                        .layout_no_wrap(text.to_string(), font.clone(), egui::Color32::WHITE)
                        .size()
                        .x
                };
                // A tab: the space before it, its button, its ×.
                let close = width(icon::X, &egui::FontId::proportional(10.0)) + pad + gap;
                let more =
                    width(&format!("{} 99 more ●", icon::CARET_DOWN), &font) + pad + gap + 6.0;
                // (The path on the right elides itself; leave it a start.)
                let mut room = ui.available_width() - 48.0;
                let mut shown = 0;
                for (i, d) in self.open_docs.iter().enumerate() {
                    let tab = 6.0 + width(&tab_label(d), &font) + pad + gap + close;
                    let rest = if i + 1 < self.open_docs.len() {
                        more
                    } else {
                        0.0
                    };
                    if tab + rest > room {
                        break;
                    }
                    room -= tab;
                    shown += 1;
                }
                shown
            };
            for (i, d) in self.open_docs.iter().enumerate().take(shown) {
                ui.add_space(6.0);
                if ui
                    .add(egui::Button::new(RichText::new(tab_label(d)).color(c::TEXT_WEAK)).small())
                    .on_hover_text(format!("{} — switch to this scene", d.path.display()))
                    .clicked()
                {
                    self.cmds.push(Cmd::SwitchScene(i));
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new(icon::X).size(10.0))
                            .small()
                            .frame(false),
                    )
                    .on_hover_text("Close (asks first when it has unsaved edits)")
                    .clicked()
                {
                    self.cmds.push(Cmd::CloseScene(i));
                }
            }
            if shown < self.open_docs.len() {
                ui.add_space(6.0);
                let hidden = self.open_docs.len() - shown;
                let dirty = self.open_docs[shown..].iter().any(Doc::dirty);
                let title = format!(
                    "{} {hidden} more{}",
                    icon::CARET_DOWN,
                    if dirty { " ●" } else { "" }
                );
                let menu = ui.menu_button(RichText::new(title).color(c::TEXT_WEAK), |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(420.0)
                        .show(ui, |ui| {
                            for (i, d) in self.open_docs.iter().enumerate().skip(shown) {
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(RichText::new(icon::X).size(10.0))
                                                .small()
                                                .frame(false),
                                        )
                                        .on_hover_text(
                                            "Close (asks first when it has unsaved edits)",
                                        )
                                        .clicked()
                                    {
                                        self.cmds.push(Cmd::CloseScene(i));
                                    }
                                    if ui
                                        .button(tab_label(d))
                                        .on_hover_text(d.path.display().to_string())
                                        .clicked()
                                    {
                                        self.cmds.push(Cmd::SwitchScene(i));
                                        ui.close();
                                    }
                                });
                            }
                        });
                });
                menu.response.on_hover_text("The other open scenes");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // The file name matters most: elide the path's start to fit.
                let full = self.doc.path.display().to_string();
                let fits = ((ui.available_width() - 8.0) / 6.6).max(0.0) as usize;
                let shown = elide_start(&full, fits);
                if !shown.is_empty() {
                    ui.label(RichText::new(shown).color(c::TEXT_FAINT).size(12.0))
                        .on_hover_text(full);
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            // Counters on the right first; the last log line takes what is
            // left and truncates (a long path must not run under them).
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (w, e) = self.log.counts();
                ui.label(
                    RichText::new(format!("{:.0} fps", self.fps))
                        .monospace()
                        .color(c::TEXT_FAINT),
                );
                ui.label(
                    RichText::new(format!("{} {}", icon::TRIANGLE, self.scene_view.stats.tris))
                        .color(c::TEXT_FAINT),
                )
                .on_hover_text(
                    "Triangles in the scene view. The N64 budget is CPU time, not a \
                     triangle count: the Game view's budget HUD shows the N64 3D time \
                     (trino_core::perf::N64_COST); strict mode stops above \
                     Caps::max_3d_us_per_frame.",
                );
                let n = self.doc.entities();
                ui.label(
                    RichText::new(format!("{} {n}", icon::TREE_STRUCTURE)).color(c::TEXT_FAINT),
                );
                if e > 0 {
                    ui.label(RichText::new(format!("{} {e}", icon::X_CIRCLE)).color(c::ERROR));
                }
                if w > 0 {
                    ui.label(RichText::new(format!("{} {w}", icon::WARNING)).color(c::WARN));
                }
                let away = self.away.said.iter().map(|(_, m)| m);
                let issues: Vec<&str> = self
                    .resolved
                    .warnings
                    .iter()
                    .chain(&self.resolved.notes)
                    .chain(away)
                    .map(String::as_str)
                    .collect();
                if !issues.is_empty() {
                    let text =
                        RichText::new(format!("{} {} scene issue(s)", icon::WARNING, issues.len()));
                    let label = egui::Label::new(text.color(c::WARN));
                    let r = ui
                        .add(label.sense(egui::Sense::click()))
                        .on_hover_text(issues.join("\n"));
                    if r.clicked() {
                        self.cmds.push(Cmd::FocusTab(Tab::Problems));
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if let Some(last) = self.log.last() {
                        ui.label(RichText::new(last.level.glyph()).color(last.level.color()));
                        let text = last.text.lines().next().unwrap_or("");
                        ui.add(
                            egui::Label::new(RichText::new(text).color(c::TEXT_WEAK).size(12.0))
                                .truncate(),
                        );
                    }
                });
            });
        });
    }

    /// The *Arrange* menu (also reachable from the command palette).
    fn arrange_menu(&mut self, ui: &mut egui::Ui) {
        use crate::kit::KitCmd;
        use crate::ops::AlignTo;
        let n = self.doc.selection().len();
        ui.label(
            RichText::new(format!("{n} selected (Ctrl/Shift+click, Shift+drag)"))
                .size(11.5)
                .color(c::TEXT_FAINT),
        );
        for (axis, name) in [(0, "X"), (1, "Y"), (2, "Z")] {
            ui.menu_button(format!("{}  Align {name}", icon::ALIGN_LEFT), |ui| {
                for (to, label) in [
                    (AlignTo::Min, "min"),
                    (AlignTo::Center, "center"),
                    (AlignTo::Max, "max"),
                ] {
                    if ui.add_enabled(n >= 2, egui::Button::new(label)).clicked() {
                        self.cmds.push(Cmd::Align(axis, to));
                    }
                }
            });
        }
        for (axis, name) in [(0, "X"), (1, "Y"), (2, "Z")] {
            if ui
                .add_enabled(
                    n >= 3,
                    egui::Button::new(format!("{}  Distribute {name}", icon::DOTS_THREE)),
                )
                .clicked()
            {
                self.cmds.push(Cmd::Distribute(axis));
            }
        }
        ui.separator();
        // (Issue #370: a seeded turn, offset and scale over the authored
        // transforms; again for another seed.)
        if ui
            .add_enabled(
                n >= 1,
                egui::Button::new(format!("{}  Loosen", icon::DICE_FIVE)),
            )
            .clicked()
        {
            self.cmds.push(Cmd::Kit(KitCmd::Loosen));
        }
        if ui
            .add_enabled(n >= 1, egui::Button::new("Take loosening off"))
            .clicked()
        {
            crate::kit::tighten(self);
        }
        ui.separator();
        if ui
            .add_enabled(n >= 1, egui::Button::new(format!("{}  Array…", icon::COPY)))
            .clicked()
        {
            self.cmds.push(Cmd::Open(Dialog::array()));
        }
        if ui
            .add_enabled(
                n >= 1,
                egui::Button::new(format!("{}  Drop to surface", icon::ARROW_LINE_DOWN))
                    .shortcut_text("End"),
            )
            .clicked()
        {
            self.cmds.push(Cmd::DropToSurface);
        }
    }

    /// Every action, for the command palette: (label, hint, command).
    fn palette_items(&self) -> Vec<crate::palette::Item<Cmd>> {
        use crate::ops::AlignTo;
        let mut v: Vec<crate::palette::Item<Cmd>> = Vec::new();
        let mut add = |label: String, hint: &str, cmd: Cmd| {
            v.push(crate::palette::Item {
                label,
                hint: hint.to_string(),
                payload: cmd,
            })
        };
        add("Save".into(), "Ctrl+S", Cmd::Save);
        add("Undo".into(), "Ctrl+Z", Cmd::Undo);
        add("Redo".into(), "Ctrl+Y", Cmd::Redo);
        add(
            "Play here (in the Game view)".into(),
            "Ctrl+Shift+P",
            Cmd::PlayHere,
        );
        add("Stop playing here".into(), "Esc", Cmd::StopPlayHere);
        add("Run in Browser".into(), "Web", Cmd::RunInBrowser);
        add(
            "Export Web Package (dist/web)".into(),
            "Web",
            Cmd::ExportWeb(self.project.root.join("dist/web")),
        );
        add(
            "New scene…".into(),
            "Ctrl+N",
            Cmd::Open(Dialog::new_scene()),
        );
        add("Open scene…".into(), "Ctrl+O", Cmd::PickScene);
        add(
            "Save scene as…".into(),
            "Ctrl+Shift+S",
            Cmd::Open(Dialog::save_scene_as(&self.doc.scene.name)),
        );
        if !self.doc.is_prefab() {
            let add_file = Cmd::Open(Dialog::new_part());
            add("Add a file to the level…".into(), "File", add_file);
        }
        add("Save all".into(), "File", Cmd::SaveAll);
        add("Revert to the saved file".into(), "File", Cmd::Revert);
        add(
            "Open project… (the launcher)".into(),
            "File",
            Cmd::CloseProject,
        );
        add("Scene settings".into(), "Edit", Cmd::SceneSettings);
        add("Play / stop".into(), "Ctrl+P", Cmd::TogglePlay);
        if self.play_takes_pause().is_ok() {
            add("Pause / go on playing".into(), "F9", Cmd::PausePlay);
            add("Play one step".into(), "F10", Cmd::StepPlay);
        }
        add(
            "Create empty".into(),
            "Ctrl+Shift+N",
            Cmd::CreateEmpty(false),
        );
        add(
            "Create empty child".into(),
            "Alt+Shift+N",
            Cmd::CreateEmpty(true),
        );
        let t = self.scene_view.cam.target;
        for (name, spot) in [("Create point light", false), ("Create spot light", true)] {
            let light = crate::panels::hierarchy::new_light(spot, [t.x, 0.0, t.z]);
            add(
                name.into(),
                "GameObject",
                Cmd::Create {
                    parent: None,
                    entity: Box::new(light),
                },
            );
        }
        add(
            "Create camera".into(),
            "GameObject",
            Cmd::Create {
                parent: None,
                entity: Box::new(crate::panels::hierarchy::new_camera([t.x, 0.0, t.z])),
            },
        );
        for name in self.particles.keys() {
            let effect = crate::panels::hierarchy::new_effect(name, [t.x, 0.0, t.z]);
            add(
                format!("Create particle effect: {name}"),
                "GameObject",
                Cmd::Create {
                    parent: None,
                    entity: Box::new(effect),
                },
            );
        }
        for i in self.index.all(crate::index::CAMERA) {
            add(
                format!("Look through camera: {}", self.resolved.items[i].name),
                "View",
                Cmd::LookThrough(Some(crate::carried::camera_at(&self.resolved, i))),
            );
        }
        add("Move to view".into(), "Ctrl+Alt+F", Cmd::MoveToView);
        add("Align with view".into(), "Ctrl+Shift+F", Cmd::AlignWithView);
        add(
            "Align view to selected".into(),
            "GameObject",
            Cmd::AlignViewToSelected,
        );
        add(
            "Game camera: align with view".into(),
            "GameObject",
            Cmd::CameraToView,
        );
        add(
            "Game camera: look through".into(),
            "GameObject",
            Cmd::ViewToCamera,
        );
        add("Reset the layout".into(), "Window", Cmd::ResetLayout);
        add(
            "Create fake object…".into(),
            "Shift+A",
            Cmd::Open(Dialog::fake_object(&self.project)),
        );
        add(
            "New material…".into(),
            "Create",
            Cmd::Open(Dialog::new_material("")),
        );
        add(
            "Export scene to game code…".into(),
            "File",
            Cmd::Open(Dialog::export(&self.doc.scene.name)),
        );
        add("Select all".into(), "Ctrl+A", Cmd::SelectAll);
        add("Deselect".into(), "Esc", Cmd::Select(None));
        add("Select children".into(), "Shift+C", Cmd::SelectChildren);
        add(
            "Select all matching the Hierarchy's search".into(),
            "Edit",
            Cmd::SelectMatching,
        );
        add(
            "Duplicate selection".into(),
            "Ctrl+D",
            Cmd::DuplicateSelection,
        );
        add(
            "Duplicate selection in place".into(),
            "Ctrl+Shift+D",
            Cmd::DuplicateInPlace,
        );
        add("Delete selection".into(), "Del", Cmd::DeleteSelection);
        let replace = Dialog::replace_with(self.doc.selection());
        let label = "Replace selection with prefab…";
        add(label.into(), "GameObject", Cmd::Open(replace));
        add("Drop to surface".into(), "End", Cmd::DropToSurface);
        add("Array…".into(), "Arrange", Cmd::Open(Dialog::array()));
        use crate::kit::KitCmd;
        add("Loosen".into(), "Arrange", Cmd::Kit(KitCmd::Loosen));
        for (axis, name) in [(0, "X"), (1, "Y"), (2, "Z")] {
            for (to, t) in [
                (AlignTo::Min, "min"),
                (AlignTo::Center, "center"),
                (AlignTo::Max, "max"),
            ] {
                add(
                    format!("Align {name} — {t}"),
                    "Arrange",
                    Cmd::Align(axis, to),
                );
            }
            add(
                format!("Distribute {name}"),
                "Arrange",
                Cmd::Distribute(axis),
            );
        }
        if let Some(sel) = self.doc.sel.active()
            && let Some(e) = self.doc.scene.get(sel)
        {
            if let Some(inst) = &e.prefab {
                if !inst.overrides.is_empty() {
                    add(
                        format!("Apply overrides to {}", inst.path),
                        "Prefab",
                        Cmd::ApplyOverrides(sel.clone()),
                    );
                }
                add(
                    format!("Edit prefab {}", inst.path),
                    "Prefab",
                    Cmd::EditPrefab(inst.path.clone()),
                );
                add(
                    "Unpack prefab instance".into(),
                    "Prefab",
                    Cmd::Unpack(sel.clone()),
                );
            } else {
                add(
                    "Make prefab from selection…".into(),
                    "Prefab",
                    Cmd::Open(Dialog::make_prefab(sel.clone(), &e.name)),
                );
            }
            add("Frame selection".into(), "F", Cmd::Focus(sel.clone()));
        }
        for tab in Tab::ALL.into_iter().filter(|t| t.offered()) {
            let title = tab.title();
            // (The tab's title starts with its icon.)
            let name = title
                .split_once("  ")
                .map_or(title.as_str(), |(_, n)| n)
                .to_string();
            add(format!("Go to {name} view"), "Window", Cmd::FocusTab(tab));
        }
        {
            let name = if self.scene_view.cam.ortho {
                "Perspective view"
            } else {
                "Orthographic view"
            };
            add(name.into(), "5", Cmd::ToggleOrtho);
        }
        let scenes = crate::scenes::list_cached(&self.project.root);
        for s in scenes {
            add(
                format!("Open scene {}", s.display()),
                "File",
                Cmd::OpenScene(s),
            );
        }
        v
    }

    /// Ctrl+K: type to filter every action, Enter runs the best match.
    fn palette_window(&mut self, ctx: &egui::Context) {
        let Some(mut query) = self.palette.take() else {
            return;
        };
        let items = self.palette_items();
        let hits = crate::palette::filter(&items, &query);
        let mut run: Option<usize> = None;
        let mut keep = true;
        egui::Window::new(format!("{}  Command palette", icon::COMMAND))
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 80.0])
            .default_width(460.0)
            .min_height(60.0)
            .show(ctx, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut query)
                        .hint_text(format!("{}  Type a command…", icon::MAGNIFYING_GLASS))
                        .desired_width(f32::INFINITY),
                );
                r.request_focus();
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    keep = false;
                }
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    run = hits.first().copied();
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        for &i in hits.iter().take(40) {
                            let it = &items[i];
                            ui.horizontal(|ui| {
                                if ui.selectable_label(false, &it.label).clicked() {
                                    run = Some(i);
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(&it.hint).size(11.0).color(c::TEXT_FAINT),
                                        );
                                    },
                                );
                            });
                        }
                        if hits.is_empty() {
                            ui.label(RichText::new("no matching command").color(c::TEXT_FAINT));
                        }
                    });
            });
        if let Some(i) = run {
            let mut items = items;
            self.cmds.push(items.swap_remove(i).payload);
        } else if keep {
            self.palette = Some(query);
        }
    }

    /// Import a file dropped on the window: `.glb`/`.gltf` become models,
    /// `.png` sprites — copied under `assets/shared/<kind>/imported/` and
    /// declared in the manifest; the asset watcher bakes them.
    fn import_file(&mut self, file: &Path) -> Result<String, String> {
        let (logical, rel) = self.project.import(file)?;
        Ok(format!(
            "{} imported {logical} ({rel}) — baking",
            icon::DOWNLOAD_SIMPLE
        ))
    }

    /// The audio inspector's Play: the master or `platform`'s decode of
    /// the sound shown, on its bus, through the PC backend (created on the
    /// first Play, with the project mix applied).
    fn play_audio(
        &mut self,
        logical: &str,
        platform: Option<pipeline::Platform>,
    ) -> Result<(), String> {
        let Some((_, insp)) = self
            .audio
            .current
            .as_ref()
            .filter(|(_, i)| i.logical == logical)
        else {
            return Err(format!("{logical} isn't measured yet"));
        };
        let bus = insp.settings().map_or(trino_core::Bus::Sfx, |s| s.bus);
        let (pcm, format) = match platform {
            None => {
                let (rate, pcm) = insp.master.as_ref().map_err(Clone::clone)?;
                (pcm.clone(), (*rate, insp.master_channels))
            }
            Some(p) => {
                let col = insp
                    .columns
                    .iter()
                    .find(|c| c.platform == p)
                    .ok_or("no such platform")?;
                let m = col.result.as_ref().map_err(Clone::clone)?;
                let pcm = m.decoded.clone().ok_or_else(|| {
                    format!(
                        "{} is decoded by the console only",
                        crate::audio::codec_name(m.settings.codec)
                    )
                })?;
                (pcm, (m.rate, m.channels))
            }
        };
        let player = self
            .audio
            .player
            .get_or_insert_with(|| crate::audio::Player::new(&self.mixer.config()));
        self.mixer.apply(&mut player.audio);
        player.play((logical.to_string(), platform), &pcm, format, bus);
        Ok(())
    }

    /// Play the open scene inside the Game view (same process).
    fn start_play_here(&mut self) {
        let screen = self.game_view.internal_size();
        let target = self.game_view.target();
        let assets = (self.project.generation, self.sources_rev);
        let sources = (&mut self.product_sources, assets);
        let work = products_work(&self.project, &self.lib, &self.doc, sources, target);
        match crate::play::PlaySession::start_with(
            &self.doc.scene,
            &self.lib,
            target,
            screen,
            (&self.project.collision, &self.particles),
            self.simulate_controller,
            Some(work),
        ) {
            Ok(session) => {
                let left_out = session.left_out;
                self.game_view.play_here(session);
                self.focus_tab = Some(Tab::Game);
                self.log.toast(
                    Level::Ok,
                    format!(
                        "{} playing in the Game view — Stop or Esc ends it",
                        icon::PLAY
                    ),
                );
                // (A part that did not open has no entities to play.)
                let parts = 0..self.doc.scene.parts.len();
                let out = parts.filter(|i| self.doc.part_out(*i).is_some());
                let out = out.filter_map(|i| self.doc.part_file(i));
                let out: Vec<String> = out.map(|f| f.display().to_string()).collect();
                if !out.is_empty() {
                    self.log.toast(
                        Level::Warn,
                        format!(
                            "{} Play here is without what {} would add: not in the level (its \
                             row in the Hierarchy says why)",
                            icon::WARNING,
                            out.join(", ")
                        ),
                    );
                }
                if left_out > 0 {
                    self.log.toast(
                        Level::Warn,
                        format!(
                            "{} Play here has room for {} entities: {left_out} of this scene's are \
                             not in it. Play this scene, in its own window, has them all.",
                            icon::WARNING,
                            showcase::CAPACITY
                        ),
                    );
                }
            }
            Err(e) => self.log.toast(Level::Error, e),
        }
    }

    /// Play here again from the scene's start, recording (issue #67).
    pub fn record_play_here(&mut self) {
        let players = self.game_view.play.as_ref().map(|s| s.players);
        self.game_view.play = None;
        self.start_play_here();
        if let Some(s) = self.game_view.play.as_mut() {
            if let Some(p) = players {
                s.players = p;
            }
            s.begin_recording();
            self.log.toast(
                Level::Ok,
                format!(
                    "{} recording — Save in the Game view's bar ends it",
                    icon::RECORD
                ),
            );
        }
    }

    /// Write a finished recording under `<project>/recordings/`.
    pub fn save_recording(&mut self, bytes: &[u8]) {
        let scene = self.doc.scene.name.clone();
        let path = crate::play::recording_path(&self.project.root, &scene);
        let result = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, bytes));
        match result {
            Ok(()) => {
                let frames = trino_core::replay::Header::parse(bytes).map_or(0, |h| h.frames);
                self.log.toast(
                    Level::Ok,
                    format!(
                        "recorded {frames} frames: {} (cargo xtask replay dump)",
                        path.display()
                    ),
                );
            }
            Err(e) => self
                .log
                .toast(Level::Error, format!("{}: {e}", path.display())),
        }
    }

    /// Play here again from the scene's start, replaying `path`.
    pub fn replay_here(&mut self, path: &std::path::Path) {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                self.log
                    .toast(Level::Error, format!("{}: {e}", path.display()));
                return;
            }
        };
        self.game_view.play = None;
        self.start_play_here();
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if let Some(s) = self.game_view.play.as_mut() {
            match s.load_replay(&bytes, &name) {
                Ok(()) => {
                    if s.replay.as_ref().is_some_and(|r| r.other_start) {
                        self.log.toast(
                            Level::Warn,
                            format!("{name} starts from another state than this scene's"),
                        );
                    }
                }
                Err(e) => self.log.toast(Level::Error, format!("{name}: {e}")),
            }
        }
    }

    fn stop_play_here(&mut self) {
        if let Some(s) = self.game_view.play.take() {
            self.log.info(format!(
                "play here stopped after {} frames ({}/{} coins)",
                s.frames, s.game.coins, s.game.total_coins
            ));
        }
    }

    /// `cargo xtask <verb> web …` for this project (the engine's xtask, so
    /// it works from any project; `--project` for one outside the engine):
    /// what the editor's Web actions run, and what an agent types.
    pub fn web_command(
        root: &std::path::Path,
        verb: &str,
        out: Option<&std::path::Path>,
    ) -> Vec<String> {
        let engine = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut args: Vec<String> = vec![
            "run".into(),
            "--manifest-path".into(),
            engine.join("Cargo.toml").display().to_string(),
            "-p".into(),
            "xtask".into(),
            "--".into(),
            verb.into(),
            "web".into(),
        ];
        if root.join("trino.toml").is_file() {
            args.extend(["--project".into(), root.display().to_string()]);
        }
        if let Some(out) = out {
            args.extend([
                "--release".into(),
                "--out".into(),
                out.display().to_string(),
            ]);
        }
        args
    }

    /// Build for the Web, serve it and open the default browser (the local
    /// server runs until Stop, like Play).
    fn run_in_browser(&mut self) {
        if self.play.is_some() {
            self.log
                .toast(Level::Warn, "a game is already running: Stop it first");
            return;
        }
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let args = Self::web_command(&self.project.root, "run", None);
        self.log.info(format!("$ cargo {}", args.join(" ")));
        let mut cmd = Command::new(cargo);
        cmd.args(&args);
        match crate::game_process::GameProcess::spawn(cmd, "the Web build") {
            Ok(child) => {
                // (cargo starts xtask long before the build is served.)
                self.play = Some(child.ready_at("[web] serving"));
                self.log.toast(
                    Level::Ok,
                    format!(
                        "{} building for the Web — the browser opens when it is served",
                        icon::GLOBE
                    ),
                );
            }
            Err(e) => self
                .log
                .toast(Level::Error, format!("run in browser failed: {e}")),
        }
    }

    /// Write a ready-to-deploy Web package to `out` in the background.
    fn export_web(&mut self, out: PathBuf) {
        if self.export.is_some() {
            self.log
                .toast(Level::Warn, "a Web export is already running");
            return;
        }
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let args = Self::web_command(&self.project.root, "build", Some(&out));
        self.log.info(format!("$ cargo {}", args.join(" ")));
        match Command::new(cargo).args(&args).spawn() {
            Ok(child) => {
                self.export = Some((child, out));
                self.log.toast(
                    Level::Ok,
                    format!("{} exporting the Web package…", icon::GLOBE),
                );
            }
            Err(e) => self
                .log
                .toast(Level::Error, format!("Web export failed: {e}")),
        }
    }

    /// What "Play the game" runs, for the toolbar's texts: read from the
    /// project's files every two seconds at most (a tooltip and a menu ask
    /// every frame; `toggle_play` reads them when it starts one).
    fn game_command(&mut self) -> Result<PlayCommand, String> {
        if let Some((at, cmd)) = &self.game_cmd
            && at.elapsed() < std::time::Duration::from_secs(2)
        {
            return cmd.clone();
        }
        let cmd = play_command(&self.project.root, &engine_dir(), false, false);
        self.game_cmd = Some((std::time::Instant::now(), cmd.clone()));
        cmd
    }

    /// `trino.toml` changed (the Project tab, a text editor, an agent):
    /// what follows from it is read again.
    fn project_settings_changed(&mut self) {
        self.shipping.reload_ship(&self.project.root);
        self.has_game = has_game(&self.project.root);
        self.ships = crate::budget::Ships::of(&self.project.root);
        self.game_cmd = None;
    }

    /// Whether `tab` is docked somewhere (tests).
    #[cfg(test)]
    pub(crate) fn has_tab(&self, tab: Tab) -> bool {
        self.dock
            .as_ref()
            .is_some_and(|d| d.find_tab(&tab).is_some())
    }

    /// What the running game or scene player printed since the last frame,
    /// into the Console, and its end, with the reason when it failed.
    fn poll_play(&mut self) {
        if !self.after_save.busy()
            && let Some(mode) = self.play_waits.take()
        {
            self.launch_if_made(mode);
        }
        let Some(play) = &mut self.play else { return };
        let polled = play.poll();
        let label = play.label.clone();
        for line in polled.lines {
            let said = line.trim_start();
            if said.starts_with("error") || said.contains("panicked at") {
                self.log
                    .output(Level::Error, format!("{label}: {}", line.trim_end()));
            } else {
                self.log.output(Level::Info, line.trim_end());
            }
        }
        if polled.skipped > 0 {
            self.log.output(
                Level::Info,
                format!("... and {} more line(s) from {label}", polled.skipped),
            );
        }
        if let Some(exit) = polled.exit {
            self.play = None;
            self.play_link = None;
            if exit.ok {
                self.log.info(format!("{label} ended"));
            } else {
                self.log.toast(
                    Level::Error,
                    format!(
                        "{label} did not run ({}). The Console has the rest.",
                        exit.summary
                    ),
                );
            }
        }
    }

    /// Stop what runs in its own window, or start `mode`.
    fn toggle_play(&mut self, mode: PlayMode) {
        if let Some(child) = self.play.take() {
            let label = child.label.clone();
            child.stop();
            self.play_link = None;
            self.log.info(format!("{label} stopped"));
            return;
        }
        if self.play_waits.take().is_some() {
            self.log.info("play called off");
            return;
        }
        if mode == PlayMode::Here {
            return self.start_play_here();
        }
        // The scene player reads the scene's file, so what is open is saved
        // first, or it would play something else. Running the game never
        // creates a scene file: a project whose game builds its world in code
        // has none, and opening it in the editor must not leave one behind.
        // (With nothing to save it is asked too: another program's text that was
        // refused would play, and it is not what is on the screen.)
        let on_disk = self.project.root.join(&self.doc.path).is_file();
        if mode == PlayMode::Scene || on_disk {
            let ready = self.doc.may_write(Saving::OnTheWay);
            let ready = ready.and_then(|()| match self.doc.dirty() {
                true => self.save_scene(Saving::OnTheWay),
                false => Ok(()),
            });
            if let Err(e) = ready {
                self.log.toast(Level::Error, format!("not played: {e}"));
                return;
            }
        }
        // The game opens the scene a prefab is being edited over.
        if mode == PlayMode::GameHere
            && let Some(d) = &mut self.parked
        {
            let (path, dirty) = (d.path.clone(), d.dirty());
            let ready = d.may_write(Saving::OnTheWay);
            let ready = ready.and_then(|()| match dirty {
                true => {
                    let kept = self.save_open(&path, Saving::OnTheWay, &mut Vec::new());
                    kept.map(|kept| {
                        if let Some(why) = kept {
                            self.log.toast(Level::Error, why);
                        }
                    })
                }
                false => Ok(()),
            });
            if let Err(e) = ready {
                self.log.toast(Level::Error, format!("not played: {e}"));
                return;
            }
        }
        // A game that reads what the project's command makes of the scene
        // starts once it is made.
        self.after_save.pump(&self.project.root, &mut self.log);
        if self.after_save.busy() {
            self.play_waits = Some(mode);
            self.log
                .info("play starts when the command after the save is done");
            return;
        }
        self.launch_if_made(mode);
    }

    /// Start `mode`, unless the project's command did not do its work for
    /// what was saved: the game would open on the level as it was, as if
    /// nothing had happened. Said once, so Play again starts it anyway.
    fn launch_if_made(&mut self, mode: PlayMode) {
        let files = match self.after_save.take_unmade().as_slice() {
            [] => return self.launch_play(mode),
            [one] => one.clone(),
            [one, more @ ..] => format!("{one} and {} more", more.len()),
        };
        self.log.toast(
            Level::Warn,
            format!(
                "Play did not start: the project's command after a save did not do its work \
                 for {files}. Play again starts with what is there"
            ),
        );
    }

    /// Start `mode` in its own process, with what is open already saved.
    fn launch_play(&mut self, mode: PlayMode) {
        let scene = mode == PlayMode::Scene;
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let trace = self.profiler.is_shown();
        let play = match play_command(&self.project.root, &engine_dir(), scene, trace) {
            Ok(p) => p,
            Err(e) => {
                self.log.toast(Level::Error, format!("play: {e}"));
                return;
            }
        };
        self.log.info(format!("$ cargo {}", play.args.join(" ")));
        let mut cmd = Command::new(cargo);
        cmd.args(&play.args)
            .env("TRINO_SIM", self.game_view.profile_key());
        if scene {
            cmd.env("TRINO_SCENE", &self.doc.path);
        }
        // What the game is asked to open, and Pause and Step (ADR 0100).
        self.play_link = self.link_play(mode, &mut cmd);
        // The PC runs at the preset the Game view previews (#55).
        if self.game_view.profile == SimProfile::Native {
            cmd.env("TRINO_QUALITY", self.game_view.quality.key());
        }
        // The language the editor previews (#59): the PC platform's
        // `system_language` reads it.
        if let Some(lang) = &self.localization.preview {
            cmd.env("TRINO_LANG", lang);
        }
        // With the Profiler showing, the run is traced and the tab follows
        // it (issue #79, #105 item 5): one click to attach.
        if trace && play.args.iter().any(|a| a == "trino-core/trace") {
            let log = self.project.root.join("target/traces/pc.log");
            cmd.env("TRINO_TRACE", &log);
            self.profiler.follow(log);
        }
        match crate::game_process::GameProcess::spawn(cmd, play.label.clone()) {
            Ok(child) => {
                self.play = Some(child.listen_for(trino_platform_pc::play_link::CONTROLS_LINE));
                self.log.toast(
                    Level::Ok,
                    format!(
                        "{} {}: building, then it opens in its own window (the Console \
                         shows the build; the first one takes a while)",
                        icon::PLAY,
                        play.label
                    ),
                );
            }
            Err(e) => {
                self.play_link = None;
                self.log.toast(
                    Level::Error,
                    format!("play: cargo did not start ({e}). Is Rust installed and on the PATH?"),
                );
            }
        }
    }

    /// Leave the editor (`to`): at once when nothing is unsaved, else after
    /// the question (Save / Don't Save / Cancel).
    pub fn leave(&mut self, ctx: &egui::Context, to: Leave) {
        if self.any_dirty() {
            self.closing = Some(to);
        } else {
            self.leave_now(ctx, to);
        }
    }

    fn leave_now(&mut self, ctx: &egui::Context, to: Leave) {
        // The command after the save just made (or an earlier one) runs to
        // its end: closing would cut it in the middle of what it writes.
        if to != Leave::Tab {
            self.after_save.pump(&self.project.root, &mut self.log);
            if self.after_save.busy() {
                self.closing = Some(to);
                self.closing_waits = true;
                return;
            }
        }
        self.closing = None;
        self.closing_waits = false;
        match to {
            Leave::Quit => {
                self.close_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Leave::Launcher => {
                self.close_confirmed = true;
                self.close_project = true;
            }
            Leave::Tab => {
                if let Some(i) = self.closing_tab_index() {
                    let d = self.open_docs.remove(i);
                    self.log.info(format!("closed {}", d.path.display()));
                }
                self.closing_tab = None;
                self.keep_unsaved();
            }
            // After an update: the new editor on this project, then out.
            Leave::Restart => {
                let project = std::env::current_dir().ok();
                match self.update.restart(project.as_deref()) {
                    Ok(()) => {
                        self.close_confirmed = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(e) => self.log.toast(Level::Error, format!("restart: {e}")),
                }
            }
        }
    }

    /// The window's close button with unsaved edits: hold the close and
    /// ask. (A scripted run that closes itself is never held.)
    fn hold_close(&mut self, ctx: &egui::Context) {
        let asked = ctx.input(|i| i.viewport().close_requested());
        // (Not `screenshot.is_some()` alone: the hook clears it on the frame
        // it asks for the close.)
        let scripted = self.smoke_frames.is_some()
            || self.screenshot.is_some()
            || !crate::scenes::interactive();
        if !asked || self.close_confirmed || scripted {
            return;
        }
        // (Asked again while the command after a save runs: close. `any_dirty`
        // is not for every frame: it compares the scene.)
        if self.any_dirty() || (self.after_save.busy() && !self.closing_waits) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = Some(Leave::Quit);
        }
    }

    /// The files of every document that a save has something for.
    #[cfg(test)]
    pub fn unsaved(&self) -> Vec<String> {
        std::iter::once(&self.doc)
            .chain(self.parked.as_ref())
            .chain(self.open_docs.iter())
            .flat_map(Doc::unsaved)
            .map(|p| p.display().to_string())
            .collect()
    }

    /// The files the question before `to` lists, worked out again when one of
    /// its documents, or what is known of its files, changed.
    fn leaving(&mut self, to: Leave, tab: Option<usize>) -> Vec<String> {
        let docs: Vec<&Doc> = match (to, tab) {
            (Leave::Tab, Some(i)) => vec![&self.open_docs[i]],
            _ => std::iter::once(&self.doc)
                .chain(&self.parked)
                .chain(&self.open_docs)
                .collect(),
        };
        let of: Vec<[u64; 3]> = docs.iter().map(|d| d.unsaved_of()).collect();
        if self.leaving.0 != of {
            let files = docs.iter().flat_map(|d| d.unsaved());
            let files = files.map(|p| p.display().to_string()).collect();
            self.leaving = (of, files);
        }
        self.leaving.1.clone()
    }

    fn leave_window(&mut self, ctx: &egui::Context) {
        self.hold_close(ctx);
        let Some(to) = self.closing else {
            self.leaving = Default::default();
            return;
        };
        if self.closing_waits {
            return self.leave_after_command(ctx, to);
        }
        let tab = self.closing_tab_index();
        // The tab is gone (closed some other way): nothing to ask or do.
        if to == Leave::Tab && tab.is_none() {
            self.closing = None;
            self.closing_tab = None;
            return;
        }
        let unsaved = self.leaving(to, tab);
        // Saved (or reverted) while the question showed: nothing to ask.
        if unsaved.is_empty() {
            return self.leave_now(ctx, to);
        }
        let mut answer: Option<bool> = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("trino-leave")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new(format!("{}  Unsaved changes", icon::WARNING)).heading());
            ui.add_space(6.0);
            ui.label("These have edits that are not in their files yet:");
            for path in &unsaved {
                ui.label(
                    RichText::new(path)
                        .monospace()
                        .size(12.0)
                        .color(c::TEXT_WEAK),
                );
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::primary_button(ui, "Save").clicked() {
                        answer = Some(true);
                    }
                    if ui.button("Don't Save").clicked() {
                        answer = Some(false);
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        let save = |app: &mut App| match (to, tab) {
            (Leave::Tab, Some(i)) => {
                let path = app.open_docs[i].path.clone();
                let kept = app.save_open(&path, Saving::Asked, &mut Vec::new());
                kept.and_then(|kept| kept.map_or(Ok(()), Err))
            }
            (Leave::Tab, None) => Ok(()),
            _ => app.save_all(),
        };
        match answer {
            Some(true) => match save(self) {
                Ok(()) => self.leave_now(ctx, to),
                Err(e) => {
                    self.closing = None;
                    self.closing_tab = None;
                    self.log.toast(Level::Error, e);
                }
            },
            Some(false) => {
                let discarded: Vec<PathBuf> = match (to, tab) {
                    (Leave::Tab, Some(i)) => vec![self.open_docs[i].path.clone()],
                    _ => {
                        let unsaved = self.docs().filter(|d| d.dirty());
                        unsaved.map(|d| d.path.clone()).collect()
                    }
                };
                for doc in discarded {
                    self.discard_paint(&doc);
                }
                self.leave_now(ctx, to)
            }
            None if cancel => {
                self.closing = None;
                self.closing_tab = None;
            }
            None => {}
        }
    }

    /// Leaving with the project's command after a save still running: it
    /// ends first, unless the person closes anyway.
    fn leave_after_command(&mut self, ctx: &egui::Context, to: Leave) {
        if !self.after_save.busy() {
            return self.leave_now(ctx, to);
        }
        let mut now = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("trino-leave-command")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new("Finishing the save").heading());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("The project's command after a save is running.");
            });
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                now = ui.button("Close Now").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if now {
            self.after_save.stop(&mut self.log);
            self.leave_now(ctx, to);
        } else if cancel || modal.should_close() {
            self.closing = None;
            self.closing_waits = false;
        }
    }

    /// Where the tab `Leave::Tab` asks about is now.
    fn closing_tab_index(&self) -> Option<usize> {
        let path = self.closing_tab.as_ref()?;
        self.open_docs.iter().position(|d| &d.path == path)
    }

    /// File › Open Scene: the project's scenes (subfolders too), filtered
    /// as you type; Enter or a click opens.
    fn scene_picker_window(&mut self, ctx: &egui::Context) {
        let Some(mut pick) = self.scene_picker.take() else {
            return;
        };
        let mut open: Option<PathBuf> = None;
        let mut keep = true;
        let front = self.doc.path.clone();
        let modal = egui::Modal::new(egui::Id::new("trino-open-scene")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(RichText::new(format!("{}  Open Scene", icon::FOLDER_OPEN)).heading());
            ui.add_space(6.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut pick.filter)
                    .hint_text(format!("{}  Filter scenes…", icon::MAGNIFYING_GLASS))
                    .desired_width(f32::INFINITY),
            );
            r.request_focus();
            let hits = crate::scenes::filter(&pick.scenes, &pick.filter);
            let last = hits.len().saturating_sub(1);
            let (up, down, enter) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::Enter),
                )
            });
            if down {
                pick.cursor += 1;
            }
            if up {
                pick.cursor = pick.cursor.saturating_sub(1);
            }
            pick.cursor = pick.cursor.min(last);
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for (i, p) in hits.iter().enumerate() {
                        let label =
                            format!("{}  {}", icon::CUBE_TRANSPARENT, crate::scenes::stem(p));
                        ui.horizontal(|ui| {
                            let r = ui
                                .selectable_label(i == pick.cursor, label)
                                .on_hover_text(p.display().to_string());
                            if r.clicked() {
                                open = Some((*p).clone());
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let note = if **p == front {
                                        "open".to_string()
                                    } else {
                                        elide_start(&p.display().to_string(), 44)
                                    };
                                    ui.label(RichText::new(note).size(11.0).color(c::TEXT_FAINT));
                                },
                            );
                        });
                    }
                    if hits.is_empty() {
                        ui.label(
                            RichText::new(if pick.scenes.is_empty() {
                                "This project has no scene yet: File › New Scene makes one."
                            } else {
                                "No scene matches."
                            })
                            .color(c::TEXT_FAINT),
                        );
                    }
                });
            if enter {
                open = hits.get(pick.cursor).map(|p| (*p).clone());
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    // (Every scene of the project is listed, the ones
                    // outside `scenes/` after it.)
                    RichText::new("every *.scene.ron in the project")
                        .monospace()
                        .size(11.0)
                        .color(c::TEXT_FAINT),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        keep = false;
                    }
                });
            });
        });
        if modal.should_close() {
            keep = false;
        }
        if let Some(p) = open {
            self.cmds.push(Cmd::OpenScene(p));
        } else if keep {
            self.scene_picker = Some(pick);
        }
    }

    /// Help › Coming from Unity.
    fn unity_window(&mut self, ctx: &egui::Context) {
        if !self.show_unity {
            return;
        }
        let mut open = true;
        let mut guide = false;
        egui::Window::new(format!("{}  Coming from Unity", icon::BOOK_OPEN))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(560.0);
                guide = crate::unity::ui(ui);
            });
        self.show_unity = open;
        if guide {
            self.cmds
                .push(Cmd::Reveal(crate::unity::guide_path(&engine_dir())));
        }
    }

    /// Where to click `tab`'s header, the first of its place in the dock.
    #[cfg(test)]
    pub fn first_tab_header(&self, tab: Tab) -> Option<egui::Pos2> {
        let dock = self.dock.as_ref()?;
        let at = dock.find_tab(&tab)?;
        let place = dock[at.surface][at.node].rect()?;
        (at.tab.0 == 0).then(|| place.min + egui::vec2(30.0, 12.0))
    }

    /// The window's title: the document, an unsaved mark, the project.
    pub fn title(&self) -> String {
        format!(
            "{}{} - {} - Trino Editor",
            self.doc.title(),
            if self.any_dirty() { "*" } else { "" },
            self.project_name
        )
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = self.title();
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    /// `menu`: one was open when the frame began. Esc closed it, and does
    /// nothing else (the snap settings stay open while they change).
    fn shortcuts(&mut self, ctx: &egui::Context, menu: bool) {
        // Flying the Scene view (RMB held): Shift+A is boost + strafe there.
        // (RMB is checked too: a flight the view didn't see end, because
        // another tab took its place, must not mute the shortcuts.)
        let flying = self.scene_view.flying() && ctx.input(|i| i.pointer.secondary_down());
        // (Nor under the "unsaved changes" and "recover" questions: they must
        // be answered first, and their Esc is their own.)
        let asking = self.closing.is_some() || !self.left.is_empty();
        if ctx.egui_wants_keyboard_input() || flying || asking {
            return;
        }
        use egui::{Key, KeyboardShortcut, Modifiers};
        let sc = |m: Modifiers, k: Key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)))
        };
        // Unity's tool keys and F work wherever the pointer is: a person
        // selects in the Hierarchy and presses W, E, R or F without taking
        // the mouse back to the Scene view. (The view reads them itself
        // while hovered, with the same result; Play here sends the keys to
        // the game instead; a flight, where W A S D Q E steer the camera,
        // returned above.)
        if self.game_view.play.is_none() && self.dialog.is_none() && self.palette.is_none() {
            use crate::tools::gizmo::GizmoMode;
            let plain = |k: Key| ctx.input(|i| i.modifiers.is_none() && i.key_pressed(k));
            if plain(Key::Q) {
                self.scene_view.hand = true;
            }
            for (key, mode) in [
                (Key::W, GizmoMode::Translate),
                (Key::E, GizmoMode::Rotate),
                (Key::R, GizmoMode::Scale),
                (Key::T, GizmoMode::Shape),
            ] {
                if plain(key) {
                    self.scene_view.gizmo = mode;
                    self.scene_view.hand = false;
                    self.scene_view.brush.on = false;
                }
            }
            if plain(Key::B) {
                self.scene_view.brush.on = !self.scene_view.brush.on;
                self.scene_view.hand = false;
            }
            // Unity's: the pivot, and what the axes are.
            if plain(Key::Z) {
                self.scene_view.tools.toggle_pivot();
            }
            if plain(Key::X) {
                self.scene_view.tools.toggle_space();
            }
            if plain(Key::F)
                && let Some(sel) = self.doc.sel.active().cloned()
            {
                self.cmds.push(Cmd::Focus(sel));
            }
            // The Kit tab's (issue #370): of the picked part, else of the
            // selected ones. Without a kit read they are nobody's.
            if crate::kit::chosen_key(self).is_some() {
                use crate::kit::KitCmd;
                for (key, cmd) in [
                    (Key::OpenBracket, KitCmd::Turn(-1)),
                    (Key::CloseBracket, KitCmd::Turn(1)),
                    (Key::B, KitCmd::Variant),
                    (Key::N, KitCmd::Replace),
                ] {
                    if plain(key) {
                        self.cmds.push(Cmd::Kit(cmd));
                    }
                }
                if self.kit.armed.is_some() && sc(Modifiers::NONE, Key::Escape) {
                    self.cmds.push(Cmd::Kit(KitCmd::Stop));
                }
            }
        }
        // A real keyboard's Ctrl+C / Ctrl+X never arrive as keys: the window
        // layer (egui-winit) turns them into Copy / Cut events, and Ctrl+V
        // into the Paste event `handle_paste` reads. Text selected in a
        // label (the Console) keeps its own copy.
        let (copy, cut) = clipboard_keys(ctx);
        let (copy, cut) = (
            copy || sc(Modifiers::COMMAND, Key::C),
            cut || sc(Modifiers::COMMAND, Key::X),
        );
        // Longer chords first: `consume_shortcut` matches a chord's keys
        // whatever else is held.
        if sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::S) {
            if !self.doc.is_prefab() {
                self.cmds
                    .push(Cmd::Open(Dialog::save_scene_as(&self.doc.scene.name)));
            }
        } else if sc(Modifiers::COMMAND, Key::S) {
            self.cmds.push(Cmd::Save);
        }
        if sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::N) {
            self.cmds.push(Cmd::CreateEmpty(false));
        } else if sc(Modifiers::ALT | Modifiers::SHIFT, Key::N) {
            self.cmds.push(Cmd::CreateEmpty(true));
        } else if sc(Modifiers::COMMAND, Key::N) {
            self.cmds.push(Cmd::Open(Dialog::new_scene()));
        }
        if sc(Modifiers::COMMAND, Key::O) {
            self.cmds.push(Cmd::PickScene);
        }
        if sc(Modifiers::COMMAND | Modifiers::ALT, Key::F) {
            self.cmds.push(Cmd::MoveToView);
        } else if sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::F) {
            self.cmds.push(Cmd::AlignWithView);
        }
        let some = self.doc.sel.active().is_some();
        if some && sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::D) {
            self.cmds.push(Cmd::DuplicateInPlace);
        } else if sc(Modifiers::SHIFT, Key::D) {
            self.cmds.push(Cmd::Select(None));
        }
        if some && sc(Modifiers::SHIFT, Key::C) {
            self.cmds.push(Cmd::SelectChildren);
        }
        // Over the Animation tab's Graph mode, Ctrl+Z and Delete act on the
        // graph (a state or a transition), not on the scene.
        let over_anim = self.anim_area.is_some_and(|(frame, rect)| {
            ctx.cumulative_frame_nr().saturating_sub(frame) <= 1
                && ctx.pointer_latest_pos().is_some_and(|p| rect.contains(p))
        });
        // And over the palette the Inspector shows, on its file (issue
        // #367).
        let over_palette = matches!(self.asset_sel, Some(AssetSel::Palette(_)))
            && self.palette_edit.as_ref().is_some_and(|e| {
                e.area.is_some_and(|(frame, rect)| {
                    ctx.cumulative_frame_nr().saturating_sub(frame) <= 1
                        && ctx.pointer_latest_pos().is_some_and(|p| rect.contains(p))
                })
            });
        if sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || sc(Modifiers::COMMAND, Key::Y) {
            // The graph keeps no redo: right after one of its undos, over
            // the tab, a redo must not replay an unrelated scene step.
            if over_palette {
                crate::surface_palette::redo(self);
            } else if !(over_anim && self.graph_undone) {
                self.cmds.push(Cmd::Redo);
            }
        }
        if sc(Modifiers::COMMAND, Key::Z) {
            self.graph_undone = over_anim && self.anim.wants_undo();
            if over_palette {
                crate::surface_palette::undo(self);
            } else if self.graph_undone {
                self.anim.undo_graph();
            } else {
                self.cmds.push(Cmd::Undo);
            }
        }
        if over_anim && self.anim.wants_delete() && sc(Modifiers::NONE, Key::Delete) {
            self.anim.delete_selected();
        }
        if sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::P) {
            if self.game_view.play.is_some() {
                self.stop_play_here();
            } else {
                self.start_play_here();
            }
        }
        if self.game_view.play.is_some() && sc(Modifiers::NONE, Key::Escape) {
            self.stop_play_here();
        }
        // The shortcut list is closed before Esc reaches the selection.
        if self.show_shortcuts && sc(Modifiers::NONE, Key::Escape) {
            self.show_shortcuts = false;
        }
        if sc(Modifiers::COMMAND, Key::P) {
            self.cmds.push(Cmd::TogglePlay);
        }
        // (Without a run that takes them they do nothing, as Stop does.)
        if self.play_takes_pause().is_ok() {
            if sc(Modifiers::NONE, Key::F9) {
                self.cmds.push(Cmd::PausePlay);
            }
            if sc(Modifiers::NONE, Key::F10) {
                self.cmds.push(Cmd::StepPlay);
            }
        }
        if sc(Modifiers::COMMAND, Key::V) {
            self.cmds.push(Cmd::Paste);
        }
        if sc(Modifiers::COMMAND, Key::K) {
            self.palette = Some(String::new());
        }
        if sc(Modifiers::COMMAND, Key::A) {
            self.cmds.push(Cmd::SelectAll);
        }
        if some {
            if sc(Modifiers::COMMAND, Key::D) {
                self.cmds.push(Cmd::DuplicateSelection);
            }
            if sc(Modifiers::NONE, Key::End) {
                self.cmds.push(Cmd::DropToSurface);
            }
            if copy || cut {
                self.cmds.push(Cmd::CopySelection);
            }
            if cut {
                self.cmds.push(Cmd::DeleteSelection);
            }
            if sc(Modifiers::NONE, Key::Delete) {
                self.cmds.push(Cmd::DeleteSelection);
            }
            if sc(Modifiers::NONE, Key::F2) {
                self.cmds.push(Cmd::Rename);
            }
            if !menu && sc(Modifiers::NONE, Key::Escape) {
                self.cmds.push(Cmd::Select(None));
            }
        } else if !menu && self.asset_sel.is_some() && sc(Modifiers::NONE, Key::Escape) {
            // An asset in the Inspector: Esc goes back to the scene's
            // settings.
            self.cmds.push(Cmd::Select(None));
        }
        if sc(Modifiers::SHIFT, Key::A) {
            self.cmds
                .push(Cmd::Open(Dialog::fake_object(&self.project)));
        }
        if sc(Modifiers::NONE, Key::F1) {
            self.show_shortcuts = !self.show_shortcuts;
        }
    }

    fn shortcuts_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_shortcuts;
        egui::Window::new(format!("{}  Keyboard shortcuts", icon::INFO))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                // A long list in a small window: it scrolls.
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 140.0).max(160.0))
                    .show(ui, |ui| {
                        let mut first = true;
                        for (title, rows) in SHORTCUTS {
                            if !first {
                                ui.add_space(8.0);
                            }
                            first = false;
                            ui.label(RichText::new(*title).family(theme::bold()));
                            egui::Grid::new(("shortcuts", *title))
                                .num_columns(2)
                                .spacing([24.0, 5.0])
                                .show(ui, |ui| {
                                    for (k, what) in *rows {
                                        ui.label(
                                            RichText::new(*k).monospace().color(c::ACCENT_TEXT),
                                        );
                                        ui.label(*what);
                                        ui.end_row();
                                    }
                                });
                        }
                    });
            });
        self.show_shortcuts = open;
    }

    /// Make some of the pictures this frame showed and did not have, or had
    /// of what the asset was before.
    fn make_pictures(&mut self, ctx: &egui::Context) {
        let mut left = PER_FRAME;
        let (mut made, mut more) = (0, false);
        let stamp = (self.thumb_rev, self.project.generation, self.lib.rev());
        // (One may be shown twice: the second finds it made.)
        for picture in self.wanted.take() {
            match picture {
                Picture::Model(l) => {
                    let Some(m) = self.project.models.get(&l).filter(|m| m.thumb.is_none()) else {
                        continue;
                    };
                    if left.models == 0 {
                        more = true;
                        continue;
                    }
                    left.models -= 1;
                    let img = self.thumbs.model(m, &self.project);
                    let filter = egui::TextureOptions::LINEAR;
                    let tex = ctx.load_texture(format!("thumb:{l}"), img, filter);
                    self.project.models.get_mut(&l).unwrap().thumb = Some(tex);
                }
                Picture::Sprite(l) => {
                    let Some(s) = self
                        .project
                        .sprites
                        .get_mut(&l)
                        .filter(|s| s.thumb.is_none())
                    else {
                        continue;
                    };
                    if left.sprites == 0 {
                        more = true;
                        continue;
                    }
                    left.sprites -= 1;
                    // A thumbnail, not the sprite: the texture inspector
                    // uploads the texels themselves.
                    let img = crate::textures::fit(
                        SPRITE_THUMB.min(crate::textures::max_side(ctx)),
                        s.width as usize,
                        s.height as usize,
                        &s.rgba,
                    );
                    let filter = egui::TextureOptions::NEAREST;
                    s.thumb = Some(ctx.load_texture(format!("sprite:{l}"), img, filter));
                }
                Picture::Material(l) => {
                    let Some(d) = self.lib.materials.get(&l) else {
                        continue;
                    };
                    if (self.material_thumbs.get(&l)).is_some_and(|(old, _)| old == d) {
                        continue;
                    }
                    if left.materials == 0 {
                        more = true;
                        continue;
                    }
                    left.materials -= 1;
                    let d = d.clone();
                    let img = self.thumbs.material(&d.params(None));
                    let filter = egui::TextureOptions::LINEAR;
                    let tex = ctx.load_texture(format!("mat:{l}"), img, filter);
                    self.material_thumbs.insert(l, (d, tex));
                }
                Picture::Prefab(l) => {
                    if !self.lib.prefabs.contains_key(&l)
                        || (self.prefab_thumbs.get(&l)).is_some_and(|(s, _)| *s == stamp)
                    {
                        continue;
                    }
                    if left.prefabs == 0 {
                        more = true;
                        continue;
                    }
                    left.prefabs -= 1;
                    let mut scene = Scene::new("thumb");
                    let mut e = Entity::new("p");
                    e.prefab = Some(PrefabInstance::new(l.clone()));
                    scene.entities.push(e);
                    let items = resolve(&scene, &self.lib, 0.0).items;
                    let img = self.thumbs.items(&items, &self.project);
                    let filter = egui::TextureOptions::LINEAR;
                    let tex = ctx.load_texture(format!("prefab:{l}"), img, filter);
                    self.prefab_thumbs.insert(l, (stamp, tex));
                }
            }
            made += 1;
        }
        #[cfg(test)]
        {
            self.tally.pictures += made;
        }
        if made > 0 || more {
            ctx.request_repaint();
        }
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        screenshot_hook(
            ctx,
            self.frames,
            &mut self.screenshot,
            &mut self.screenshot_requested,
            self.smoke_frames.is_none(),
        );
    }
}

/// `TRINO_EDITOR_SCREENSHOT`: once `frames` reaches the shot's frame, ask
/// for a screenshot, save it as a PNG when it arrives, and close the
/// window if `close`. Shared by the editor and the project launcher.
pub fn screenshot_hook(
    ctx: &egui::Context,
    frames: u64,
    screenshot: &mut Option<(u64, PathBuf)>,
    requested: &mut bool,
    close: bool,
) {
    let Some((frame, path)) = screenshot.clone() else {
        return;
    };
    if frames >= frame && !*requested {
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        *requested = true;
    }
    let shot = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })
    });
    if let Some(image) = shot {
        let [w, h] = image.size;
        let file = std::fs::File::create(&path).expect("screenshot file");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().expect("png header");
        writer.write_image_data(image.as_raw()).expect("png data");
        eprintln!("screenshot saved to {}", path.display());
        *screenshot = None;
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    ctx.request_repaint();
}

/// The `TRINO_EDITOR_SCREENSHOT` hook: `(frame, path)`.
pub fn screenshot_from_env() -> Option<(u64, PathBuf)> {
    std::env::var("TRINO_EDITOR_SCREENSHOT").ok().map(|p| {
        let frames = std::env::var("TRINO_EDITOR_SCREENSHOT_FRAME")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30);
        (frames, PathBuf::from(p))
    })
}

/// Whether `file` (from the project's folder) may hold a model's mesh, on
/// whichever platform (`assets/n64/models/x.glb`).
fn is_mesh_master(file: &str) -> bool {
    let ends = [".glb", ".gltf", ".bin", ".prim.ron"];
    file.starts_with("assets/") && ends.iter().any(|e| file.to_ascii_lowercase().ends_with(e))
}

/// Console model bakes keyed by (target, model id): `Some` for a model
/// with its own source on that console, `None` for one it does not bake
/// (the tiers too: a model can be on the New 3DS only).
#[derive(Default)]
pub struct ConsoleModels {
    bakes: HashMap<(trino_scene::Target, u32), Option<Vec<u8>>>,
    /// The models a platform bakes from a master of its own, a tier's under
    /// its console's.
    pub own: HashMap<(trino_scene::Target, u32), OwnModel>,
}

/// What the levels of detail ask of such a model (issue #376).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnModel {
    pub tris: usize,
    /// How far a generated level is from that master's mesh, metres.
    pub error: Option<f32>,
}

impl ConsoleModels {
    /// The levels each platform draws of the models it has a master of its
    /// own for (`Library::own_lods`): what `cargo xtask scene budget` draws
    /// there.
    pub fn own_lods(&self, project: &Project) -> [BTreeMap<String, Vec<trino_scene::ModelLod>>; 4] {
        let mut out: [BTreeMap<String, Vec<trino_scene::ModelLod>>; 4] = Default::default();
        for (&(target, id), own) in &self.own {
            let of = project.model_by_id(trino_core::ModelId(id));
            let Some((of, _)) = of
                .and_then(|m| m.lod.as_ref())
                .filter(|_| own.error.is_some())
            else {
                continue;
            };
            let here = &mut out[target.index()];
            if here.contains_key(of) {
                continue;
            }
            let tris = |m: &crate::project::ModelAsset| {
                self.own.get(&(target, m.id)).map_or(m.tris, |o| o.tris)
            };
            let levels = project.models.values().filter_map(|m| {
                let (_, error) = m.lod.as_ref().filter(|(o, _)| o == of)?;
                let own = self.own.get(&(target, m.id)).and_then(|o| o.error);
                Some(trino_scene::ModelLod {
                    path: m.logical.clone(),
                    error: own.unwrap_or(*error),
                    tris: tris(m),
                })
            });
            let full = project.models.get(of).map_or(usize::MAX, tris);
            let drawn = pipeline::model::useful_levels(full, levels.collect());
            here.insert(of.clone(), drawn);
        }
        out
    }
}

impl std::ops::Deref for ConsoleModels {
    type Target = HashMap<(trino_scene::Target, u32), Option<Vec<u8>>>;

    fn deref(&self) -> &Self::Target {
        &self.bakes
    }
}

/// The models whose console build differs from the PC's (see
/// `App::console_models`); `cargo xtask scene budget` bakes each platform
/// the same way.
pub fn console_models(assets: &Path) -> ConsoleModels {
    use trino_scene::Target;
    let mut all = ConsoleModels::default();
    let Ok(manifest) = pipeline::Manifest::load(&assets.join("manifest.toml")) else {
        return all;
    };
    let palettes = pipeline::palette::PaletteMemo::default();
    let out = &mut all.bakes;
    for t in [
        Target::Web,
        Target::N64,
        Target::N3ds,
        Target::N64Expanded,
        Target::N3dsNew,
    ] {
        let p = pipeline::Platform::of(t);
        for (name, d) in &manifest.models {
            let id = trino_core::asset_id(&format!("models/{name}"));
            if !d.bakes_for(t) {
                out.insert((t, id), None);
                continue;
            }
            // A tier draws its console's bake (one build, one source).
            if let Some(Some(blob)) = out.get(&(t.base(), id)) {
                let blob = blob.clone();
                out.insert((t, id), Some(blob));
                continue;
            }
            let pc = pipeline::resolve_source(assets, pipeline::Platform::Pc, &d.file).ok();
            let own = pipeline::resolve_source(assets, p, &d.file).ok();
            // Its own source there, or a model the PC doesn't bake at all
            // (a console's or a tier's only: the editor has no bake of it).
            // A relief strip is each console's own too (issue #368).
            let strip = d.relief_edges.is_some();
            if own.is_some() && (own != pc || !d.bakes_for(Target::Pc) || strip) {
                let made = own.and_then(|src| {
                    let opts = manifest.model_options(assets, p, name, d, &palettes).ok()?;
                    pipeline::model::bake_model_measured(&src, &opts).ok()
                });
                let (blob, error) = made.unzip();
                let mesh = blob.as_deref().map(trino_core::Mesh::from_tmdl);
                if let Some(Ok(mesh)) = mesh {
                    let (tris, error) = (mesh.index_count / 3, error.flatten());
                    all.own.insert((t.base(), id), OwnModel { tris, error });
                }
                out.insert((t, id), blob);
            }
        }
    }
    all
}

/// Every impostor settings file under `assets/impostors/`, by name.
fn load_impostor_defs(
    assets: &Path,
) -> std::collections::BTreeMap<String, pipeline::impostor::ImpostorDef> {
    pipeline::impostor::names(assets)
        .into_iter()
        .filter_map(|n| {
            pipeline::impostor::load_def(assets, &n)
                .ok()
                .map(|d| (n, d))
        })
        .collect()
}

/// `text` cut to its last `max` characters, starting with "…" when cut
/// (nothing when even "…" + a few characters wouldn't fit).
pub fn elide_start(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        text.to_string()
    } else if max < 6 {
        String::new()
    } else {
        let tail: String = text.chars().skip(n - (max - 1)).collect();
        format!("…{tail}")
    }
}

/// `text` cut to its first `max` characters, ending with "…" when cut.
pub fn elide_end(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let head: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

/// `abs` relative to the working directory. Watchers may report
/// canonicalized paths (`/private/var/...` on macOS, `\\?\C:\...` on
/// Windows), so fall back to comparing canonical forms — for deleted files,
/// canonicalize the parent and re-append the name.
fn relative_to(abs: &Path, cwd: &Path, cwd_canon: &Path) -> PathBuf {
    if let Ok(r) = abs.strip_prefix(cwd) {
        return r.to_path_buf();
    }
    let canon = std::fs::canonicalize(abs).ok().or_else(|| {
        let parent = std::fs::canonicalize(abs.parent()?).ok()?;
        Some(parent.join(abs.file_name()?))
    });
    canon
        .and_then(|c| c.strip_prefix(cwd_canon).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| abs.to_path_buf())
}

/// What Assets › Reimport All asks the bake for (no asset has this name).
const REIMPORT_ALL: &str = "Reimport All";

/// Whether this frame holds a Copy and a Cut event that are the scene's to
/// answer (see `App::shortcuts`): not while text selected in a label will
/// take them.
fn clipboard_keys(ctx: &egui::Context) -> (bool, bool) {
    let label_text = ctx
        .with_plugin::<egui::text_selection::LabelSelectionState, _>(|s| s.has_selection())
        .unwrap_or(false);
    if label_text {
        return (false, false);
    }
    ctx.input(|i| {
        (
            i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
            i.events.iter().any(|e| matches!(e, egui::Event::Cut)),
        )
    })
}

/// What a message calls some entities.
fn named(entities: &[Entity]) -> String {
    match entities {
        [e] => e.name.clone(),
        all => format!("{} entities", all.len()),
    }
}

/// To the half unit. (`+ 0.0`: a small negative value rounds to `-0.0`,
/// which the Inspector then shows and the scene file keeps as `-0.0`.)
fn snap_half(v: f32) -> f32 {
    (v * 2.0).round() / 2.0 + 0.0
}

/// Another window takes the focus: a button let go over there may never be
/// told here, and egui would drag on, or find nothing new in the next press.
/// Whatever is held is let go now, clicks nothing and drops nothing.
///
/// Before any widget of the frame: each sees its drag stop in this one only,
/// and some write their file then.
fn let_go_without_focus(ctx: &egui::Context) {
    let left = |e: &egui::Event| matches!(e, egui::Event::WindowFocused(false));
    if ctx.input(|i| i.events.iter().any(left)) {
        ctx.stop_dragging();
        egui::DragAndDrop::clear_payload(ctx);
        ctx.input_mut(|i| i.pointer = Default::default());
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dt = self.last_frame.elapsed().as_secs_f32();
        self.last_frame = Instant::now();
        if dt > 0.0 {
            self.fps = self.fps * 0.9 + (1.0 / dt) * 0.1;
        }

        let_go_without_focus(&ctx);
        self.sync_files();
        if std::mem::take(&mut self.leave_name)
            && let Some(field) = self.name_field
        {
            ctx.memory_mut(|m| m.surrender_focus(field));
        }
        self.groups.sync(&self.project.manifest_path());
        self.follow_maps();
        self.handle_paste(&ctx);
        // Files dropped on the window: import (models / sprites).
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            self.cmds.push(Cmd::ImportFiles(dropped));
        }
        if std::mem::take(&mut self.play_here_on_start) {
            // Dev hooks (issue #67): TRINO_EDITOR_REPLAY=<file.trec> replays
            // it in the Game view (paused at TRINO_EDITOR_REPLAY_FRAME), and
            // TRINO_EDITOR_PLAY=record starts recording.
            if let Ok(file) = std::env::var("TRINO_EDITOR_REPLAY") {
                self.replay_here(std::path::Path::new(&file));
                if let Some(frame) = std::env::var("TRINO_EDITOR_REPLAY_FRAME")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    && let Some(s) = self.game_view.play.as_mut()
                {
                    s.seek(frame);
                    if let Some(r) = s.replay.as_mut() {
                        r.playing = false;
                    }
                }
            } else if std::env::var("TRINO_EDITOR_PLAY").as_deref() == Ok("record") {
                self.record_play_here();
            } else {
                self.start_play_here();
            }
        }
        self.after_save.pump(&self.project.root, &mut self.log);
        if self.after_save.take_question() {
            self.cmds.push(Cmd::FocusTab(Tab::Console));
        }
        self.poll_play();
        if let Some((child, what)) = &mut self.shipping.job
            && let Ok(Some(status)) = child.try_wait()
        {
            let line = format!("{what}: {status}");
            if status.success() {
                self.log.toast(
                    Level::Ok,
                    format!("{} {what} done: see the Console", icon::PACKAGE),
                );
            } else {
                self.log.toast(
                    Level::Error,
                    format!("{what} failed ({status}): see the Console"),
                );
            }
            self.shipping.last_job = Some(line);
            self.shipping.job = None;
        }
        if let Some((child, out)) = &mut self.export
            && let Ok(Some(status)) = child.try_wait()
        {
            if status.success() {
                self.log.toast(
                    Level::Ok,
                    format!("{} Web package written to {}", icon::GLOBE, out.display()),
                );
            } else {
                self.log.toast(
                    Level::Error,
                    format!("Web export failed ({status}): see the Console"),
                );
            }
            self.export = None;
        }

        // A LOD preview belongs to the entity it was started on.
        if self
            .lod_preview
            .as_ref()
            .is_some_and(|(p, _)| self.doc.sel.active() != Some(p))
        {
            self.lod_preview = None;
        }
        // Resolve once per frame; bump the revision when content changed.
        let time = self.time();
        #[cfg(test)]
        {
            self.tally = Tally::default();
        }
        // (First: the levels a console draws are in the library.)
        if self.console_models.0 != self.project.generation {
            self.console_models = (
                self.project.generation,
                std::sync::Arc::new(console_models(&self.project.assets_dir())),
            );
            self.follow_own_lods();
        }
        let work = self.resolve_kept();
        self.settle_parts();
        let content = self.content();
        // The Scene view goes with the camera it looks through, wherever the
        // edits took it.
        let (path, scene) = (self.doc.followed(), &self.doc.scene);
        let away = path.is_some_and(|p| self.doc.is_away(p));
        let kept = self
            .scene_view
            .keep_looking(path, scene, &self.resolved, away);
        if let Err(why) = kept {
            self.log.info(why);
        }
        if self.scene_view.through().is_none() && self.doc.followed().is_some() {
            self.doc.follow(None);
        }
        // Entities with an animation graph play it in place (issue #65; Play
        // carries them by its root motion).
        let dt = (time - self.graph_clock).clamp(0.0, 0.25);
        self.graph_clock = time;
        if self.graph_gen != self.project.generation {
            // A rebake can change the clips a graph names: build them again.
            self.graph_gen = self.project.generation;
            self.graph_play.clear();
        }
        let graphs = self.index.has(index::GRAPH);
        if graphs {
            let _ = self.graph_play.step(&mut self.resolved.items, dt);
        }
        // (Nobody sees it while another tab is over it, and a large scene
        // costs as much again.)
        let small = self.doc.entities() <= crate::later::IN_FRAME;
        if small || self.game_view.shown(&ctx) {
            self.follow_game(work);
        } else {
            self.game_behind = true;
        }
        if self.seen != (content.0, content.1) {
            self.rev += 1;
            self.scene_rev += 1;
            self.seen = (content.0, content.1);
        }
        // The consoles' frames, once per content change (not per animated
        // frame: the estimate is from the scene camera at time 0).
        self.keep_budgets(&ctx);
        crate::kit::read(self, &ctx);
        // The ripple hook keeps one ringing on the selection (screenshots).
        if self.ripple_hook
            && self.ripples.is_empty()
            && !self.resolved.items.is_empty()
            && let Some(path) = self.doc.sel.active().cloned()
        {
            self.drop_ripple(&path);
        }
        // Water flows and ripples ring out like animations play.
        let dt = self.ripple_tick.elapsed().as_secs_f32();
        self.ripple_tick = Instant::now();
        self.ripples.update(dt.min(0.1));
        let moves = |index: &Index, kept: &Kept, of: &Resolved| {
            index.has(index::FLOWS | index::SCROLLS) || kept.plays(of)
        };
        // (A console may show what the PC does not.)
        let of_console = !self.game_is_pc && !self.game_behind;
        // (Plants move in the scene's wind.)
        let blows = self.doc.scene.environment.wind.is_some()
            && (self.resolved.items.iter())
                .any(|i| i.art.as_ref().is_some_and(|a| a.foliage.is_some()));
        let has_anim = blows
            || moves(&self.index, &self.kept, &self.resolved)
            || (of_console && moves(&self.index_game, &self.kept_game, &self.resolved_game))
            || !self.ripples.is_empty();
        if self.animate && has_anim {
            self.rev += 1; // animated content re-renders every frame
            ctx.request_repaint();
        }
        // A previewed caption counts down (issue #96).
        if self.access.caption.tick() {
            self.rev += 1;
            ctx.request_repaint();
        }

        let menu = egui::Popup::is_any_open(&ctx);
        egui::Panel::top("menu")
            .frame(
                egui::Frame::new()
                    .fill(c::BG0)
                    .inner_margin(Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| self.menu_bar(ui));
        egui::Panel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(c::BG0)
                    .inner_margin(Margin::symmetric(10, 4)),
            )
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(c::BG0)
                    .inner_margin(Margin::symmetric(10, 3))
                    .stroke(Stroke::new(1.0, c::BG1)),
            )
            .show(ui, |ui| self.status_bar(ui));

        let width = ui.available_width();
        let mut dock = self.dock.take().unwrap_or_else(|| default_dock(width));
        if let Some(tab) = self.focus_tab.take() {
            match dock.find_tab(&tab) {
                Some(path) => {
                    let _ = dock.set_active_tab(path);
                }
                // A tab the default layout leaves out (Net: the center's
                // strip is full at 960 px) opens beside the focused one;
                // the Kit tab beside the Inspector, so the Scene view it
                // places into stays in view.
                None => {
                    if tab == Tab::Kit
                        && let Some(path) = dock.find_tab(&Tab::Inspector)
                    {
                        dock.set_focused_node_and_surface(path.node_path());
                    }
                    dock.push_to_focused_leaf(tab);
                }
            }
        }
        let style = theme::dock_style(ui.style());
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(c::BG0))
            .show(ui, |ui| {
                egui_dock::DockArea::new(&mut dock)
                    .style(style)
                    .show_close_buttons(false)
                    .show_leaf_close_all_buttons(false)
                    .show_leaf_collapse_buttons(false)
                    .show_secondary_button_hint(false)
                    .show_inside(ui, &mut TabView { app: self });
            });
        self.dock = Some(dock);

        // Dialogs and floating windows.
        if let Some(mut d) = self.dialog.take() {
            match d.show(&ctx, self) {
                crate::dialogs::Outcome::Keep => self.dialog = Some(d),
                crate::dialogs::Outcome::Close => self.dialog_error = None,
                // Run it now: a command that fails (a name already taken)
                // leaves the dialog open with what was typed and the reason.
                crate::dialogs::Outcome::Run(cmd) => match self.run(*cmd, &ctx) {
                    Ok(()) => self.dialog_error = None,
                    Err(e) => {
                        // (What it left changed is none of another's doing.)
                        self.dialog_of = None;
                        self.dialog_error = Some(e);
                        self.dialog = Some(d);
                    }
                },
            }
        }
        self.shortcuts_window(&ctx);
        self.unity_window(&ctx);
        crate::material_preview::window(self, &ctx);
        self.palette_window(&ctx);
        self.scene_picker_window(&ctx);
        crate::update::frame(self, &ctx);
        self.leave_window(&ctx);
        crate::autosave::window(self, &ctx);
        self.shortcuts(&ctx, menu);
        self.run_cmds(&ctx);
        if self.kept_choice != self.scene_view.choice {
            self.kept_choice = self.scene_view.choice;
            self.kept_choice.remember(&self.project.root);
        }
        self.doc.sync();
        self.make_pictures(&ctx);
        self.say_news();
        self.poll_problems(&ctx);
        self.update_title(&ctx);
        #[cfg(test)]
        if let Some(demo) = &self.demo {
            crate::ui_tests_shell::draw_demo(&ctx, demo);
        }

        // Undo + pending file writes: once the user is done interacting.
        let settled = !ctx.input(|i| i.pointer.any_down()) && !ctx.egui_wants_keyboard_input();
        let naming = self.naming.as_ref();
        if naming.is_some_and(|n| !ctx.memory(|m| m.has_focus(n.field))) {
            self.finish_naming();
        }
        self.doc.commit(settled);
        if settled {
            self.flush_pending();
        }
        crate::autosave::frame(self, &ctx);
        // The command after a save ends whether or not a hand is on the
        // mouse: its lines, and the next run, wait for a frame.
        if self.after_save.needs_a_frame() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        if self.log.show_toasts(&ctx) {
            ctx.request_repaint();
        }
        self.handle_screenshot(&ctx);

        self.frames += 1;
        if let Some(max) = self.smoke_frames {
            ctx.request_repaint();
            if self.frames >= max {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn on_exit(&mut self) {
        self.flush_pending();
        if let Some(child) = self.play.take() {
            child.stop();
        }
        // The copies go when somebody said what to do with the edits. The
        // window may also end with nobody asked: the display server went
        // away, macOS' Quit.
        let answered = self.close_confirmed || !self.any_dirty();
        if !answered {
            self.keep_unsaved();
        }
        match self.autosave.take() {
            Some(keep) if answered => keep.end(),
            Some(keep) => keep.leave(),
            None => {}
        }
    }
}

/// The panel layout for a window `width` points wide: the Hierarchy and
/// the Inspector keep a usable width (200 / 300 px) at the editor's
/// minimum window size, and their usual share of a big one.
fn default_dock(width: f32) -> egui_dock::DockState<Tab> {
    // Dev hook (screenshots): TRINO_EDITOR_TAB=scene|game|level|animation|ui
    // picks the focused center tab (`mixer` the bottom one:
    // `App::focus_tab`).
    let tabs = match std::env::var("TRINO_EDITOR_TAB").as_deref() {
        Ok("level") => vec![
            Tab::Level,
            Tab::Scene,
            Tab::Game,
            Tab::Animation,
            Tab::Ui,
            Tab::Localization,
            Tab::Project,
            Tab::Profiler,
        ],
        Ok("game") => vec![
            Tab::Game,
            Tab::Scene,
            Tab::Level,
            Tab::Animation,
            Tab::Ui,
            Tab::Localization,
            Tab::Project,
            Tab::Profiler,
        ],
        Ok("animation") => vec![
            Tab::Animation,
            Tab::Scene,
            Tab::Game,
            Tab::Level,
            Tab::Ui,
            Tab::Localization,
            Tab::Project,
            Tab::Profiler,
        ],
        _ => vec![
            Tab::Scene,
            Tab::Game,
            Tab::Level,
            Tab::Animation,
            Tab::Ui,
            Tab::Localization,
            Tab::Project,
            Tab::Profiler,
        ],
    };
    let tabs = tabs.into_iter().filter(|t| t.offered()).collect();
    let mut dock = egui_dock::DockState::new(tabs);
    let surface = dock.main_surface_mut();
    let width = width.max(1.0);
    let left = (200.0 / width).clamp(0.17, 0.3);
    let rest = width * (1.0 - left);
    let right = (300.0 / rest).clamp(0.28, 0.45);
    let [center, _left] =
        surface.split_left(egui_dock::NodeIndex::root(), left, vec![Tab::Hierarchy]);
    let [center, _right] = surface.split_right(center, 1.0 - right, vec![Tab::Inspector]);
    let [_, _bottom] = surface.split_below(
        center,
        0.70,
        vec![
            Tab::Assets,
            Tab::Mixer,
            Tab::Quality,
            Tab::Memory,
            Tab::Accessibility,
            Tab::Console,
            Tab::Problems,
        ],
    );
    dock
}

struct TabView<'a> {
    app: &'a mut App,
}

impl egui_dock::TabViewer for TabView<'_> {
    type Tab = Tab;

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        let mut t = tab.title();
        if *tab == Tab::Console {
            let (w, e) = self.app.log.counts();
            if e > 0 {
                t = format!("{t}  {} {e}", icon::X_CIRCLE);
            } else if w > 0 {
                t = format!("{t}  {} {w}", icon::WARNING);
            }
        }
        if *tab == Tab::Problems {
            let n = self.app.problems_count();
            if n > 0 {
                t = format!("{t}  {n}");
            }
        }
        t.into()
    }

    fn closeable(&mut self, _tab: &mut Tab) -> bool {
        false
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        match tab {
            Tab::Scene
            | Tab::Game
            | Tab::Console
            | Tab::Problems
            | Tab::Assets
            | Tab::Mixer
            | Tab::Quality
            | Tab::Memory
            | Tab::Accessibility
            | Tab::Level
            | Tab::Animation
            | Tab::Ui
            | Tab::Localization
            | Tab::Project
            | Tab::Profiler
            | Tab::Net
            | Tab::Saves
            | Tab::Story
            | Tab::Kit => [false, false],
            _ => [false, true],
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        let app = &mut *self.app;
        // The Accessibility tab's simulation, in every view.
        let p = app.access.preview;
        let seen = if app.access.simulate {
            p.cvd
        } else {
            trino_core::CvdMode::Off
        };
        app.scene_view.cvd_view = seen;
        app.game_view.cvd_view = seen;
        // And the players' correction filter (issue #64): the PC and the
        // Web daltonize for the mode, the simulation then shows the result.
        let fix = if p.cvd_filter {
            p.cvd
        } else {
            trino_core::CvdMode::Off
        };
        app.scene_view.cvd_filter = fix;
        app.game_view.cvd_filter = fix;
        match tab {
            Tab::Scene | Tab::Game => {
                let kind = if *tab == Tab::Scene {
                    ViewKind::Scene
                } else {
                    ViewKind::Game
                };
                if kind == ViewKind::Game && app.game_behind {
                    app.follow_game(Work::All);
                }
                let frame = ui.ctx().cumulative_frame_nr();
                // (A Game view of a console has a scene of its own.)
                if kind == ViewKind::Scene || app.game_is_pc {
                    app.with_parts(frame, true, |app| view_tab(app, ui, kind));
                } else {
                    view_tab(app, ui, kind);
                }
            }
            Tab::Level => {
                let lines = app.level.ui(ui);
                for l in lines {
                    app.log.info(l);
                }
            }
            Tab::Animation => {
                app.anim_area = Some((ui.ctx().cumulative_frame_nr(), ui.max_rect()));
                crate::anim_panel::ui(app, ui)
            }
            Tab::Hierarchy => crate::panels::hierarchy::ui(app, ui),
            Tab::Inspector => {
                let frame = ui.ctx().cumulative_frame_nr();
                app.with_parts(frame, false, |app| crate::panels::inspector::ui(app, ui));
                // (Its path as the scene has it closed.)
                let active = app.doc.sel.active().cloned();
                if let Some(naming) = app.naming.as_mut().filter(|n| n.path.is_empty()) {
                    naming.path = active.unwrap_or_default();
                }
            }
            Tab::Assets => crate::panels::assets::ui(app, ui),
            Tab::Mixer => crate::panels::mixer::ui(app, ui),
            Tab::Quality => crate::panels::quality::ui(app, ui),
            Tab::Memory => crate::panels::memory::ui(app, ui),
            Tab::Accessibility => crate::panels::access::ui(app, ui),
            Tab::Console => app.log.ui(ui),
            Tab::Problems => crate::panels::problems::ui(app, ui),
            Tab::Ui => crate::panels::ui_screens::ui(app, ui),
            Tab::Localization => crate::panels::localization::ui(app, ui),
            Tab::Project => crate::panels::shipping::ui(app, ui),
            Tab::Profiler => crate::panels::profiler::ui(app, ui),
            Tab::Net => crate::panels::net::ui(app, ui),
            Tab::Saves => crate::panels::saves::ui(app, ui),
            Tab::Story => crate::panels::story::ui(app, ui),
            Tab::Kit => crate::panels::kit::ui(app, ui),
        }
    }
}

/// The Scene or the Game view, and what is done in it.
fn view_tab(app: &mut App, ui: &mut egui::Ui, kind: ViewKind) {
    if kind == ViewKind::Game {
        // The HUD's audio line: the totals' worker runs while
        // the Game view shows.
        let key = crate::audio::key(&app.project.manifest_path(), app.project.generation);
        app.audio.totals(ui.ctx(), &app.project.assets_dir(), key);
        // And its assets RAM line (issue #56): the memory plans.
        let _ = app
            .groups
            .plans(ui.ctx(), &app.project.assets_dir(), app.project.generation);
        app.census();
    }
    app.keep_products(ui.ctx(), kind);
    let shown = if kind == ViewKind::Scene {
        &mut app.scene_view
    } else {
        &mut app.game_view
    };
    if shown.surface.view == trino_core::DebugView::Density {
        let (assets, generation) = (app.project.assets_dir(), app.project.generation);
        let platform = shown.density_platform();
        shown.surface.density = app.texel.target(&assets, generation, platform);
    }
    let open = app.open_instances();
    let open_at = app.opened_at();
    let kit_lines =
        (kind == ViewKind::Scene && app.kit.armed.is_some()).then(|| crate::kit::ghost_lines(app));
    let (resolved, index) = match kind {
        ViewKind::Game if app.game_is_pc => (&app.resolved_game, &mut app.index),
        ViewKind::Game => (&app.resolved_game, &mut app.index_game),
        ViewKind::Scene => (&app.resolved, &mut app.index),
    };
    index.select(
        resolved,
        &open,
        app.doc.sel.active().map(Vec::as_slice),
        app.doc.sel.others(),
    );
    let (index, kept) = match kind {
        ViewKind::Game if !app.game_is_pc => (&app.index_game, &app.kept_game),
        _ => (&app.index, &app.kept),
    };
    let input = ViewInput {
        scene: &app.doc.scene,
        kept: &app.doc.unwritten,
        resolved,
        products: app.products[(kind == ViewKind::Game) as usize].overlay(),
        project: &app.project,
        selected: app.doc.sel.active().map(Vec::as_slice),
        extra: app.doc.sel.others(),
        index,
        rev: app.rev,
        scene_rev: app.scene_rev,
        content: kept.content(),
        doors: &app.doors,
        animate: app.animate,
        lod_preview: app.lod_preview.as_ref().map(|(p, d)| (p.as_slice(), *d)),
        budgets: app.budgets.as_ref().map(|b| &b.1),
        tmem: Some(&app.project.tmem),
        water: (app.water_time(), app.ripples.as_slice()),
        audio: app.audio.totals.as_ref().map(|(_, t)| t),
        quality: Some(&app.quality.table),
        memory: (app.groups.ready_plans()).map(|p| (p, app.doc.groups_with(&app.census.1.groups))),
        stereo_preview: app.game_view.stereo_view != trino_platform_pc::StereoView::Off,
        ships: app.ships,
        scene_path: &app.doc.path,
        physics_cells: app.physics_cells,
        props_schema: app.lib.props_schema.as_ref(),
        prefab: app.doc.is_prefab(),
        variant: app.doc.is_variant(),
        open_at,
        sel_rev: app.doc.sel.rev(),
        posed: kept.plays(resolved),
        lib: &app.lib,
        particles: &app.particles,
        effects: app.effects,
        access: app.access.view(),
        kit: kit_lines.as_deref(),
        captions: Some((
            &app.access.caption,
            &app.localization.langs,
            app.localization.preview.as_deref(),
        )),
    };
    if kind == ViewKind::Game {
        // The previewed preset, as the Quality tab defines it.
        let q = app.quality.get(app.game_view.quality);
        app.game_view.preview_quality(q);
    }
    let view = if kind == ViewKind::Scene {
        &mut app.scene_view
    } else {
        &mut app.game_view
    };
    let actions = view.show(ui, &input);
    for a in actions {
        match a {
            ViewAction::Select(p) => app.cmds.push(Cmd::Select(p)),
            ViewAction::ToggleSelect(p) => app.cmds.push(Cmd::ToggleSelect(p)),
            ViewAction::SelectMany(ps, add) => {
                let mut ps = app.whole(ps);
                // Shift or Ctrl: the box joins the selection,
                // which keeps its active entity.
                if add {
                    let mut all = app.doc.selection();
                    let had: std::collections::HashSet<Vec<usize>> = all.iter().cloned().collect();
                    all.extend(ps.into_iter().filter(|p| !had.contains(p)));
                    ps = all;
                }
                app.cmds.push(Cmd::SelectMany(ps));
            }
            ViewAction::SetTransforms(edits) => {
                for (path, t) in edits {
                    if let Some(mut e) = app.doc.scene.own(&path) {
                        e.transform = t;
                    }
                }
            }
            ViewAction::SetShape(edit) => edit.apply(&mut app.doc.scene),
            ViewAction::Paint(files) => app.paint(files),
            ViewAction::SaveSnapSteps => app.save_snap_steps(),
            ViewAction::Drop(payload, at) => app.cmds.push(Cmd::AddAsset(payload, Some(at))),
            ViewAction::KitPointer(from, dir) => {
                app.kit.ghost = crate::kit::aim(app, from, dir).1;
            }
            ViewAction::KitPlace(from, dir) => {
                if let Some(at) = crate::kit::aim(app, from, dir).0 {
                    app.cmds.push(Cmd::Kit(crate::kit::KitCmd::Place(at)));
                }
            }
            ViewAction::PutMaterial(target, material) => {
                app.cmds.push(Cmd::PutMaterial(target, material))
            }
            ViewAction::AddDecal(entity, make_static) => {
                app.cmds.push(Cmd::AddDecal(entity, make_static))
            }
            ViewAction::Refused(why) => app.log.toast(Level::Error, why),
            ViewAction::ToggleAnimate => app.animate = !app.animate,
            ViewAction::ToggleEffects => app.effects = !app.effects,
            ViewAction::LookThrough(to) => app.cmds.push(Cmd::LookThrough(to)),
            ViewAction::OpenBudget => {
                app.cmds.push(Cmd::Select(None));
                app.scroll_to_budget = true;
            }
            ViewAction::RecordPlay => app.record_play_here(),
            ViewAction::SaveRecording(bytes) => app.save_recording(&bytes),
            ViewAction::ReplayFile(path) => app.replay_here(&path),
        }
    }
    for said in std::mem::take(&mut app.scene_view.brush.said) {
        app.log.toast(Level::Warn, said);
    }
}

/// Card frame used by panels.
pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(c::BG2.gamma_multiply(0.5))
        .stroke(Stroke::new(1.0, c::BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
}

/// The centroid (x, z) of the triangle of `tmdl`, placed by `matrix`, nearest
/// `to` across the ground plane: a point on the surface itself.
pub fn ripple_point(
    tmdl: &[u8],
    matrix: &trino_core::Mat34,
    to: trino_core::Vec3,
) -> Option<trino_core::Vec2> {
    let mesh = trino_core::render3d::Mesh::from_tmdl(tmdl).ok()?;
    let mut best: Option<(f32, trino_core::Vec2)> = None;
    for t in 0..mesh.index_count / 3 {
        let mut c = trino_core::Vec3::ZERO;
        for k in 0..3 {
            c += matrix.transform_point(mesh.position(mesh.index(t * 3 + k) as usize));
        }
        let c = trino_core::Vec2::new(c.x / 3.0, c.z / 3.0);
        let d = (c.x - to.x).powi(2) + (c.y - to.z).powi(2);
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| c)
}

/// One Console error per baked asset that did not load, with its file and
/// a Re-bake button (issue #68). An asset already listed since the last
/// reload is not listed again.
pub(crate) fn log_load_errors(log: &mut Log, project: &Project) {
    // A trim layout broken before the editor opened: no event will say so.
    for e in &project.trim_errors {
        if !log.entries.iter().rev().take(200).any(|x| &x.text == e) {
            log.push_with(Level::Error, e.clone(), None);
        }
    }
    for e in &project.load_errors {
        let text = format!("asset {} did not load: {}", e.logical, e.message);
        if log.entries.iter().rev().take(200).any(|x| x.text == text) {
            continue;
        }
        log.push_with(
            Level::Error,
            text,
            Some(crate::log::Action::Rebake {
                logical: e.logical.clone(),
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drop just left of the origin snaps to 0, not to the `-0.0` the
    /// Inspector then shows as "-0.00" and the scene file keeps.
    #[test]
    fn snapping_never_gives_a_negative_zero() {
        for v in [-0.2, -0.0, 0.0, 0.2] {
            let s = snap_half(v);
            assert_eq!(s, 0.0);
            assert!(s.is_sign_positive(), "{v} snapped to {s:?}");
            assert_eq!(format!("{s:?}"), "0.0");
        }
        assert_eq!(snap_half(-0.3), -0.5);
        assert_eq!(snap_half(0.74), 0.5);
        assert_eq!(snap_half(0.76), 1.0);
    }

    /// Play runs the engine's app in its own checkout; in a project
    /// outside it, the project's desktop crate for the game and the
    /// engine's scene player (built in the engine's tree) for a scene.
    #[test]
    fn play_runs_the_engines_app_or_the_projects_crate() {
        let strs = |c: &PlayCommand| c.args.join(" ");
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-projects");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::tempdir_in(&base).unwrap();
        let engine = Path::new("/engine");
        // The engine's own content (no trino.toml).
        let game = play_command(dir.path(), engine, false, false).unwrap();
        assert_eq!(strs(&game), "run -p trino-app-pc");
        assert_eq!(game.label, "castle64");
        let scene = play_command(dir.path(), engine, true, true).unwrap();
        assert_eq!(
            strs(&scene),
            "run -p trino-app-pc --features trino-core/trace"
        );
        // A project: its `<name>-pc` crate, or the one `[pc] package` names.
        let toml = dir.path().join("trino.toml");
        std::fs::write(&toml, "[project]\nname = \"kart\"\n").unwrap();
        let game = play_command(dir.path(), engine, false, true).unwrap();
        assert_eq!(
            strs(&game),
            "run -p kart-pc",
            "its own crate, no engine feature"
        );
        assert_eq!(game.label, "kart-pc");
        std::fs::write(
            &toml,
            "[project]\nname = \"kart\"\n[pc]\npackage = \"kart-desktop\"\n",
        )
        .unwrap();
        let game = play_command(dir.path(), engine, false, false).unwrap();
        assert_eq!(strs(&game), "run -p kart-desktop");
        let scene = play_command(dir.path(), engine, true, false).unwrap();
        assert_eq!(
            strs(&scene),
            format!(
                "run --manifest-path {} -p trino-app-pc",
                engine.join("Cargo.toml").display()
            )
        );
        assert_eq!(scene.label, "the scene player");
        // No name at all: an error that says what is missing.
        std::fs::write(&toml, "[n64]\nrtc = false\n").unwrap();
        let e = play_command(dir.path(), engine, false, false).unwrap_err();
        assert!(e.contains("[pc] package"), "{e}");
        assert!(play_command(dir.path(), engine, true, false).is_ok());
        assert!(!has_game(dir.path()), "no crate to run");
        assert_eq!(start_profile(dir.path()).0, SimProfile::N64);
        // No platforms named: the PC and the consoles (the Web is listed
        // by name); the engine's own content, every one.
        let ships = crate::budget::Ships::of(dir.path());
        assert!(ships.n64 && ships.n3ds && !ships.web, "{ships:?}");
        assert_eq!(
            crate::budget::Ships::of(&dir.path().join("no-project-here")),
            crate::budget::Ships::ALL
        );

        // A desktop crate with the game beside two tools: the game by name
        // (cargo can't choose), and the label is what will show running.
        let root = dir.path();
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "trino.toml",
            "[project]\nname = \"cooked\"\nplatforms = [\"pc\"]\n[pc]\npackage = \"cooked-pc\"\n",
        );
        write("Cargo.toml", "[workspace]\nmembers = [\"game\", \"pc\"]\n");
        write(
            "pc/Cargo.toml",
            "[package]\nname = \"cooked-pc\"\n\
             [[bin]]\nname = \"cooked-shots\"\npath = \"src/bin/shots.rs\"\n\
             [[bin]]\nname = \"cooked\"\npath = \"src/main.rs\"\n\
             [[bin]]\nname = \"cooked-bench\"\npath = \"src/bin/bench.rs\"\n",
        );
        let game = play_command(root, engine, false, false).unwrap();
        assert_eq!(strs(&game), "run -p cooked-pc --bin cooked");
        assert_eq!(game.label, "cooked");
        assert!(has_game(root));
        // A PC-only game previews and plays with the PC's look, and is
        // shown no N64 cost.
        assert_eq!(start_profile(root).0, SimProfile::Native);
        let ships = crate::budget::Ships::of(root);
        assert!(!ships.n64 && !ships.n3ds && !ships.web, "{ships:?}");
        // The project builds its game in release (its own run script):
        // Play starts from that build, until a debug build is newer.
        assert!(!built_in_release(root, "cooked"));
        let exe =
            |profile: &str| format!("target/{profile}/cooked{}", std::env::consts::EXE_SUFFIX);
        write(&exe("release"), "");
        assert!(built_in_release(root, "cooked"));
        let game = play_command(root, engine, false, false).unwrap();
        assert_eq!(strs(&game), "run --release -p cooked-pc --bin cooked");
        write(&exe("debug"), "");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(root.join(exe("debug")))
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(!built_in_release(root, "cooked"));
        // The scene player is the engine's, whatever the game's profile.
        let scene = play_command(root, engine, true, false).unwrap();
        assert!(!strs(&scene).contains("--release"));
    }

    /// The window title's project name, and the name a new unsaved scene
    /// gets when its first choice is taken.
    #[test]
    fn project_names_and_unused_scene_paths() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-projects");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::tempdir_in(&base).unwrap();
        let root = dir.path().join("my-folder");
        std::fs::create_dir_all(root.join("scenes")).unwrap();
        assert_eq!(project_name(&root), "my-folder");
        std::fs::write(root.join("trino.toml"), "[project]\nname = \"kart\"\n").unwrap();
        assert_eq!(project_name(&root), "kart");
        assert_eq!(
            unused_scene_path(&root, "untitled"),
            Path::new("scenes/untitled.scene.ron")
        );
        std::fs::write(root.join("scenes/untitled.scene.ron"), "x").unwrap();
        std::fs::write(root.join("scenes/untitled-2.scene.ron"), "x").unwrap();
        assert_eq!(
            unused_scene_path(&root, "untitled"),
            Path::new("scenes/untitled-3.scene.ron")
        );
    }

    /// Run in Browser and Export Web Package run the engine's xtask (any
    /// project), `--project` for one outside the engine, `--out` for an
    /// export: the command an agent types.
    #[test]
    fn web_actions_run_the_engines_xtask() {
        let dir = tempfile::tempdir().unwrap();
        let run = App::web_command(dir.path(), "run", None);
        let i = run.iter().position(|a| a == "--").unwrap();
        assert_eq!(run[i + 1..], ["run", "web"]);
        assert!(run.contains(&"xtask".to_string()));
        assert!(
            !run.contains(&"--project".to_string()),
            "no trino.toml: the engine"
        );
        std::fs::write(dir.path().join("trino.toml"), "").unwrap();
        let out = dir.path().join("dist/web");
        let export = App::web_command(dir.path(), "build", Some(&out));
        let i = export.iter().position(|a| a == "--").unwrap();
        assert_eq!(export[i + 1..i + 3], ["build", "web"]);
        let p = export.iter().position(|a| a == "--project").unwrap();
        assert_eq!(export[p + 1], dir.path().display().to_string());
        assert!(export.ends_with(&[
            "--release".into(),
            "--out".into(),
            out.display().to_string()
        ]));
    }

    /// The budgets see what each console bakes: its own source where it
    /// has one, nothing where the model is not baked, the PC bake
    /// otherwise.
    #[test]
    fn console_models_follow_overrides_and_platform_lists() {
        use trino_scene::Target;
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        let repo =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/shared/models/castle64");
        for (sub, from) in [("shared", "coin.glb"), ("n64", "boar.glb")] {
            let to = assets.join(sub).join("models");
            std::fs::create_dir_all(&to).unwrap();
            std::fs::copy(repo.join(from), to.join("coin.glb")).unwrap();
        }
        std::fs::write(
            assets.join("manifest.toml"),
            "version = 1\n\n[models.coin]\nfile = \"models/coin.glb\"\n\n\
             [models.pc_only]\nfile = \"models/coin.glb\"\nplatforms = [\"pc\"]\n\n\
             [models.new_only]\nfile = \"models/coin.glb\"\nplatforms = [\"n3ds_new\"]\n",
        )
        .unwrap();
        let m = console_models(&assets);
        let (coin, pc_only, new_only) = (
            trino_core::asset_id("models/coin"),
            trino_core::asset_id("models/pc_only"),
            trino_core::asset_id("models/new_only"),
        );
        let tris = |b: &[u8]| trino_core::Mesh::from_tmdl(b).unwrap().index_count / 3;
        let boar = pipeline::bake_model(&repo.join("boar.glb"), &Default::default()).unwrap();
        let n64 = m[&(Target::N64, coin)]
            .as_deref()
            .expect("the N64 override");
        assert_eq!(tris(n64), tris(&boar), "the N64 bakes the boar");
        assert!(
            !m.contains_key(&(Target::N3ds, coin)),
            "no 3DS override: PC bake"
        );
        assert_eq!(m[&(Target::N64, pc_only)], None);
        assert_eq!(m[&(Target::N3ds, pc_only)], None);
        // The tiers (issue #54): the console's bake, and their own lists.
        assert_eq!(m[&(Target::N64Expanded, coin)].as_deref(), Some(n64));
        assert!(!m.contains_key(&(Target::N3dsNew, coin)));
        assert_eq!(m[&(Target::N64Expanded, pc_only)], None);
        assert_eq!(m[&(Target::N3dsNew, pc_only)], None);
        assert_eq!(m[&(Target::N64, new_only)], None);
        let coin_bake = pipeline::bake_model(&repo.join("coin.glb"), &Default::default()).unwrap();
        let new = m[&(Target::N3dsNew, new_only)]
            .as_deref()
            .expect("on the New 3DS only: no PC bake to fall back on");
        assert_eq!(tris(new), tris(&coin_bake));
        // The Web follows the PC where no list names it, and has no source
        // of its own here.
        assert!(!m.contains_key(&(Target::Web, pc_only)));
        assert_eq!(m[&(Target::Web, new_only)], None);
        assert_eq!(m.len(), 11);
    }

    /// The consoles' budgets count their own strip (issue #368): none on the
    /// N64 unless named, the 3DS's cuts on the 3DS.
    #[test]
    fn console_models_count_each_consoles_relief_strip() {
        use trino_scene::Target;
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        for d in ["shared/models", "shared/sprites", "materials"] {
            std::fs::create_dir_all(assets.join(d)).unwrap();
        }
        std::fs::write(
            assets.join("shared/models/block.prim.ron"),
            "(shape: Box(size: (1.0, 1.0, 1.0)), color: (180, 170, 160, 255), pivot: Bottom)",
        )
        .unwrap();
        // Any picture does for a height.
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/shared/sprites/brick.png"),
            assets.join("shared/sprites/stone_h.png"),
        )
        .unwrap();
        std::fs::write(
            assets.join("materials/stone.material.ron"),
            "(version: 1, maps: (height: \"sprites/stone_h\", relief_mm: 40))",
        )
        .unwrap();
        std::fs::write(
            assets.join("manifest.toml"),
            "version = 1\n[sprites.stone_h]\nfile = \"sprites/stone_h.png\"\nkind = \"height\"\n\
             [models.block]\nfile = \"models/block.prim.ron\"\n\
             relief_edges = { material = \"materials/stone\", divisions = { pc = 6, 3ds = 2 } }\n",
        )
        .unwrap();
        let m = console_models(&assets);
        let block = trino_core::asset_id("models/block");
        let tris = |t| {
            let blob = m[&(t, block)].as_deref().expect("its own strip");
            trino_core::Mesh::from_tmdl(blob).unwrap().index_count / 3
        };
        assert_eq!(tris(Target::N64), 12);
        assert!(tris(Target::N3ds) > 100);
    }

    /// A level starts on a platform with a master of its own by how far it is
    /// from that one (#376): what `model inspect` says there.
    #[test]
    fn a_levels_start_follows_each_platforms_master() {
        use trino_scene::Target;
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        for (sub, radius) in [("shared", 0.5), ("n64", 1.5)] {
            let to = assets.join(sub).join("models");
            std::fs::create_dir_all(&to).unwrap();
            let ball = format!(
                "(shape: Sphere(radius: {radius:?}), segments: 16, color: (90, 180, 160, 255))"
            );
            std::fs::write(to.join("ball.prim.ron"), ball).unwrap();
        }
        std::fs::write(
            assets.join("manifest.toml"),
            "version = 1\n\n[models.ball]\nfile = \"models/ball.prim.ron\"\n\
             lods = { levels = 1, error = [0.05] }\n",
        )
        .unwrap();
        let mut project = Project::new(dir.path().to_path_buf());
        for line in project.bake_and_load() {
            line.unwrap();
        }
        let m = console_models(&assets);
        let made = crate::panels::levels::made(&project, &m, "models/ball");
        let said = pipeline::lods::report(&assets, "ball").unwrap();
        assert_eq!(made, said, "the Inspector and `model inspect`");
        let (pc, n64) = (said[0].starts[0].1, said[0].starts[3].1);
        assert_eq!(said[0].starts[3].0, Target::N64);
        assert_ne!(said[0].errors[3], said[0].errors[0], "two masters");

        // The budgets draw it from there too: between where the N64's own
        // level starts and where the PC's would on 240 lines.
        let as_pc = said[0].starts[2].1;
        assert!((n64 - as_pc).abs() > 0.1, "{n64} {as_pc} {pc}");
        let far = (n64 + as_pc) * 0.5;
        let scene = trino_scene::Scene::from_ron(&format!(
            "(version: 18, name: \"yard\", environment: (camera: (eye: (0.0, 0.0, -{far:.3}), \
             target: (0.0, 0.0, 0.0), fov: 60.0)), entities: [\
             (name: \"ball\", model: Some((path: \"models/ball\", lod: Auto)))])"
        ))
        .unwrap();
        let lib = Library {
            model_bounds: project.model_bounds(),
            model_lods: project.model_lods(),
            own_lods: m.own_lods(&project),
            ..Library::default()
        };
        let budgets =
            crate::budget::budgets_of(&scene, &lib, None, &|t, id| match m.get(&(t, id.0)) {
                Some(own) => own.as_deref(),
                None => project.model_by_id(id).map(|m| m.tmdl.as_slice()),
            });
        let level = |t| crate::budget::budget_of(&budgets, t).lod[1];
        for t in [Target::N64, Target::N64Expanded] {
            assert_eq!(level(t), u32::from(n64 < as_pc), "{t:?}");
        }
        assert_eq!(level(Target::N3ds), u32::from(as_pc < n64));
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(elide_start("scenes/a.scene.ron", 40), "scenes/a.scene.ron");
        assert_eq!(
            elide_start("/very/long/dir/scenes/a.scene.ron", 12),
            "…a.scene.ron"
        );
        assert_eq!(elide_start("/x/y/z.ron", 3), "");
    }

    #[test]
    fn watcher_paths_resolve_relative_even_when_canonicalized() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("prefabs")).unwrap();
        std::fs::write(root.join("prefabs/a.prefab.ron"), "x").unwrap();
        let canon = std::fs::canonicalize(&root).unwrap();
        // Plain absolute path.
        assert_eq!(
            relative_to(&root.join("prefabs/a.prefab.ron"), &root, &canon),
            PathBuf::from("prefabs/a.prefab.ron")
        );
        // Canonical form, and a deleted file (only its parent exists).
        assert_eq!(
            relative_to(&canon.join("prefabs/a.prefab.ron"), &root, &canon),
            PathBuf::from("prefabs/a.prefab.ron")
        );
        assert_eq!(
            relative_to(&canon.join("prefabs/gone.prefab.ron"), &root, &canon),
            PathBuf::from("prefabs/gone.prefab.ron")
        );
    }

    #[test]
    fn a_file_is_made_and_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.prefab.ron");
        for text in ["first", "second"] {
            replace_file(&file, text).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
    }

    // (Links, and who may write what, as Unix has them.)
    #[cfg(unix)]
    #[test]
    fn a_file_is_replaced_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.prefab.ron");
        let kept = dir.path().join("kept");
        let read = |p: &Path| std::fs::read_to_string(p).unwrap();
        replace_file(&file, "first").unwrap();
        std::fs::hard_link(&file, &kept).unwrap();
        replace_file(&file, "second").unwrap();
        assert_eq!((&*read(&file), &*read(&kept)), ("second", "first"));

        let lock = |on: bool| {
            let mut may = std::fs::metadata(&file).unwrap().permissions();
            may.set_readonly(on);
            std::fs::set_permissions(&file, may).unwrap();
        };
        lock(true);
        assert!(replace_file(&file, "third").is_err());
        assert_eq!(read(&file), "second");
        lock(false);

        {
            let link = dir.path().join("link.prefab.ron");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            replace_file(&link, "fourth").unwrap();
            assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
            assert_eq!(read(&file), "fourth");

            // A link to no file yet: the file it names is made.
            let (named, to_none) = (dir.path().join("named"), dir.path().join("to-none"));
            std::os::unix::fs::symlink("named", &to_none).unwrap();
            replace_file(&to_none, "made").unwrap();
            assert!(std::fs::symlink_metadata(&to_none).unwrap().is_symlink());
            assert_eq!(read(&named), "made");

            // Who may read and write the old file may the new one.
            use std::os::unix::fs::PermissionsExt;
            let may = |p: &Path, mode: u32| {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
            };
            may(&file, 0o600);
            replace_file(&file, "fifth").unwrap();
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);

            // A folder that takes no new file: written where it is.
            let locked = dir.path().join("locked");
            std::fs::create_dir(&locked).unwrap();
            let inside = locked.join("b.prefab.ron");
            std::fs::write(&inside, "old").unwrap();
            may(&locked, 0o500);
            let done = replace_file(&inside, "new");
            may(&locked, 0o700);
            done.unwrap();
            assert_eq!(read(&inside), "new");
        }
    }
}
