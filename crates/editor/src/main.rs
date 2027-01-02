//! Trino Editor: a Unity/Blender-style shell over the real engine backend.
//!
//! - **Scene view** renders through `PcRenderer` (render-to-texture on
//!   eframe's wgpu device) with an orbit camera, grid, picking and a
//!   move/rotate/scale gizmo; the **Game view** shows the scene camera at a
//!   console's resolution and look.
//! - Scenes, prefabs, materials and fake objects are **text files** that
//!   hot-reload both ways: edit them here, or in a text editor / AI agent,
//!   and the other side updates live.
//! - **Play** launches the game as a separate process: a crashing game never
//!   takes the editor down.
//!
//! Start: `trino-editor <project-dir>` opens that project (it becomes the
//! working directory). Without one the **project launcher** shows (recent
//! projects, open, create from a template) — unless a hook that acts on
//! an open scene is set (`TRINO_EDITOR_SCENE`, `_SELECT`, `_TAB`, ...: see
//! [`EDITOR_HOOKS`]), which opens the working directory as before.
//! `--launcher` or `TRINO_EDITOR_LAUNCHER=1` always shows the launcher.
//!
//! Dev hooks: `TRINO_EDITOR_SMOKE_FRAMES=N` closes after N frames;
//! `TRINO_EDITOR_SCREENSHOT=out.png` (+ `TRINO_EDITOR_SCREENSHOT_FRAME=N`)
//! saves a screenshot of the whole window and exits (the launcher too);
//! `TRINO_EDITOR_TAB=level` opens with the Level tab focused (`project`:
//! the Project tab, `TRINO_EDITOR_PROJECT_PAGE=packaging` its second page; `mixer`,
//! `quality`, `memory`, `ui`: the Mixer, the Quality, the Memory, the UI
//! tab); `TRINO_EDITOR_UI=<screen>[,<platform>[,<lang>[,<node id>]]]` opens
//! the UI tab on a screen (`pause,3ds,en-US,resume`);
//! `TRINO_EDITOR_QUALITY=low[,dynres]` previews a quality preset in the Game
//! view's PC and Web profiles; `TRINO_EDITOR_OPEN=audio:music/theme@n64` opens the
//! Audio inspector on a sound, its waveform over that platform's decode;
//! `TRINO_EDITOR_TRACE=<file>[@session]` (+ `TRINO_EDITOR_TRACE_B`) opens
//! traces in the Profiler tab (`TRINO_EDITOR_TAB=profiler`);
//! `TRINO_EDITOR_RECENT=<file>` keeps the recent projects there;
//! `TRINO_EDITOR_STEREO=anaglyph[:0.8]` turns the Game view's 3DS stereo
//! preview on (`side-by-side`, `left`, `right`, `flip`), with
//! `TRINO_EDITOR_GAME=3ds`; `TRINO_EDITOR_SCENE_EYE=x,y,z` puts the Scene
//! view's eye there, looking at the game camera's target;
//! `TRINO_EDITOR_VIEW=<view>[:near,far]` shows one thing the surfaces are
//! made of in the Scene and Game views (`normals`, `depth:0,50`, ...).

mod access;
mod after_save;
mod anim_face_panel;
mod anim_graph_panel;
mod anim_panel;
mod app;
mod audio;
mod autosave;
mod budget;
mod carried;
mod census;
mod changes;
mod dialogs;
mod doc;
mod dress;
#[cfg(test)]
#[path = "../../scene/tests/edits/mod.rs"]
mod edits;
mod follow;
mod game_process;
mod gizmo;
mod groups;
mod index;
mod interior;
mod kept;
mod kit;
#[cfg(test)]
mod large_project;
#[cfg(test)]
mod large_scene;
mod later;
mod launcher;
#[cfg(test)]
mod layout_audit;
#[cfg(test)]
mod level_dice;
mod level_editor;
mod level_files;
mod localization;
mod log;
mod material_preview;
mod multi;
mod net;
mod ops;
mod overlay;
mod pacing;
mod palette;
mod panels;
mod parts;
mod pictures;
mod play;
mod play_game;
mod preview;
mod products;
mod profiler;
mod project;
mod quality;
mod recent;
mod scenes;
mod selection;
mod shipping;
mod story_view;
mod surface_palette;
mod surface_upload;
mod texel;
mod text_watch;
mod textures;
mod theme;
mod tools;
mod trim_swap;
mod ui_screens;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod ui_tests_anim;
#[cfg(test)]
mod ui_tests_assets;
#[cfg(test)]
mod ui_tests_carried;
#[cfg(test)]
mod ui_tests_crawl;
#[cfg(test)]
mod ui_tests_follow;
#[cfg(test)]
mod ui_tests_handles;
#[cfg(test)]
mod ui_tests_hierarchy;
#[cfg(test)]
mod ui_tests_inspector;
#[cfg(test)]
mod ui_tests_kept;
#[cfg(test)]
mod ui_tests_kit;
#[cfg(test)]
mod ui_tests_large;
#[cfg(test)]
mod ui_tests_level;
#[cfg(test)]
mod ui_tests_level_files;
#[cfg(test)]
mod ui_tests_materials;
#[cfg(test)]
mod ui_tests_multi;
#[cfg(test)]
mod ui_tests_overrides;
#[cfg(test)]
mod ui_tests_paint;
#[cfg(test)]
mod ui_tests_palette;
#[cfg(test)]
mod ui_tests_paths;
#[cfg(test)]
mod ui_tests_picking;
#[cfg(test)]
mod ui_tests_plants;
#[cfg(test)]
mod ui_tests_play;
#[cfg(test)]
mod ui_tests_problems;
#[cfg(test)]
mod ui_tests_props;
#[cfg(test)]
mod ui_tests_shell;
#[cfg(test)]
mod ui_tests_surface;
#[cfg(test)]
mod ui_tests_tools;
#[cfg(test)]
mod ui_tests_view;
mod unity;
mod update;
mod viewport;
#[cfg(test)]
mod widget_tests;

use eframe::egui;

/// Window size: `TRINO_EDITOR_SIZE=960x600` (screenshots of small
/// windows), else 1600x940. Never below the 960x600 minimum.
fn window_size() -> [f32; 2] {
    std::env::var("TRINO_EDITOR_SIZE")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some([w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?])
        })
        .map_or([1600.0, 940.0], |[w, h]| [w.max(960.0), h.max(600.0)])
}

/// Hooks that act on an open scene: any of them set (and no project
/// argument) opens the working directory in the editor, as before the
/// launcher existed.
pub const EDITOR_HOOKS: &[&str] = &[
    "TRINO_EDITOR_SCENE",
    "TRINO_EDITOR_SELECT",
    "TRINO_EDITOR_TAB",
    "TRINO_EDITOR_OPEN",
    "TRINO_EDITOR_PLAY",
    "TRINO_EDITOR_INSPECT",
    "TRINO_EDITOR_ANIM",
    "TRINO_EDITOR_ANIM_VIEW",
    "TRINO_EDITOR_PALETTE",
    "TRINO_EDITOR_GAME",
    "TRINO_EDITOR_LOD_PREVIEW",
    "TRINO_EDITOR_AO",
    "TRINO_EDITOR_SHADOWS",
    "TRINO_EDITOR_VIEW",
    "TRINO_EDITOR_QUALITY",
    "TRINO_EDITOR_ASSET_GROUP",
    "TRINO_EDITOR_UI",
    "TRINO_EDITOR_ACCESS",
    "TRINO_EDITOR_LANG",
    "TRINO_EDITOR_TRACE",
    "TRINO_EDITOR_TRACE_B",
    "TRINO_EDITOR_STEREO",
    "TRINO_EDITOR_SCENE_EYE",
];

/// What the editor opens on start.
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    /// The project launcher.
    Launcher,
    /// This project folder (the first argument).
    Project(std::path::PathBuf),
    /// The working directory (an editor hook is set).
    Cwd,
}

/// Decide from the command line (without the program name) and the
/// environment (`env(name)`, empty values count as unset).
pub fn start(args: &[String], env: &dyn Fn(&str) -> Option<String>) -> Start {
    let set = |k: &str| env(k).is_some_and(|v| !v.is_empty());
    if args.iter().any(|a| a == "--launcher") {
        return Start::Launcher;
    }
    if let Some(dir) = args.iter().find(|a| !a.starts_with("--")) {
        return Start::Project(dir.into());
    }
    if env("TRINO_EDITOR_LAUNCHER").as_deref() == Some("1") {
        return Start::Launcher;
    }
    if EDITOR_HOOKS.iter().any(|k| set(k)) {
        return Start::Cwd;
    }
    Start::Launcher
}

/// Make `dir` the working directory (the editor's asset root) and add it
/// to the recent projects.
pub fn enter_project(dir: &std::path::Path) -> Result<(), String> {
    std::env::set_current_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if let Err(e) = recent::record_open(dir) {
        eprintln!("trino-editor: recent projects: {e}");
    }
    Ok(())
}

/// Start a new editor process on `dir` (this one is about to close).
fn respawn(dir: &std::path::Path) -> Result<(), String> {
    // (A test records the project and starts nothing.)
    if cfg!(test) {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| format!("cannot find the editor: {e}"))?;
    std::process::Command::new(exe)
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot start the editor on {}: {e}", dir.display()))
}

enum Screen {
    Launcher(Box<launcher::Launcher>),
    /// A project is about to open: its name shows for a frame or two
    /// before the bake blocks the window (minutes, for a big project's
    /// first open).
    Opening {
        name: String,
        frames: u32,
    },
    Editor(Box<app::App>),
}

/// Frames the "opening" screen shows before the bake starts (the first
/// is laid out, the second is on screen).
const OPENING_FRAMES: u32 = 3;

/// The screen while a project opens.
fn opening_ui(ui: &mut egui::Ui, name: &str) {
    use theme::c;
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(c::BG0))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.38).max(20.0));
                ui.spinner();
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(format!("Opening {name}"))
                        .size(20.0)
                        .family(theme::bold())
                        .color(c::TEXT),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(
                        "Baking the project's assets. A big project takes a few minutes; \
                         the window does not answer until it is done.",
                    )
                    .color(c::TEXT_WEAK),
                );
            });
        });
}

/// The folder's name, as the opening screen shows it.
fn folder_name(dir: &std::path::Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string())
}

/// The window's content: the launcher until a project opens, then the
/// editor.
struct Shell {
    screen: Screen,
    render_state: eframe::egui_wgpu::RenderState,
    // Hooks while the launcher shows (the editor runs its own).
    frames: u64,
    smoke_frames: Option<u64>,
    screenshot: Option<(u64, std::path::PathBuf)>,
    screenshot_requested: bool,
    /// This process already had a project open (File › Open Project led
    /// back to the launcher): the next one opens in a new process.
    had_project: bool,
    /// The project a new editor process was started on (tests read it; a
    /// test starts none).
    #[cfg_attr(not(test), allow(dead_code))]
    respawned: Option<std::path::PathBuf>,
}

impl eframe::App for Shell {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let launcher = match &mut self.screen {
            Screen::Editor(app) => {
                app.ui(ui, frame);
                // File › Open Project: the editor is done (everything is
                // saved or was let go), the launcher takes the window.
                if app.close_project {
                    eframe::App::on_exit(app.as_mut());
                    self.had_project = true;
                    self.screen = Screen::Launcher(Box::new(launcher::Launcher::from_env()));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title("Trino Editor".into()));
                    ctx.request_repaint();
                }
                return;
            }
            Screen::Opening { name, frames } => {
                opening_ui(ui, name);
                *frames += 1;
                ctx.request_repaint();
                if *frames >= OPENING_FRAMES {
                    let app = app::App::open(&ctx, self.render_state.clone());
                    self.screen = Screen::Editor(Box::new(app));
                }
                return;
            }
            Screen::Launcher(l) => l,
        };
        if let Some(dir) = launcher.ui(ui) {
            if self.had_project {
                // A second project in this process would move the working
                // directory under the first one's worker threads (bakes,
                // memory plans, texture measurements read relative paths):
                // it opens in a new editor process, and this one closes.
                match launcher::check_project(&dir).and_then(|d| respawn(&d).map(|()| d)) {
                    Ok(dir) => {
                        self.respawned = Some(dir);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(e) => launcher.open_error = Some(e),
                }
                return;
            }
            match launcher::check_project(&dir).and_then(|d| enter_project(&d).map(|()| d)) {
                Ok(dir) => {
                    self.screen = Screen::Opening {
                        name: folder_name(&dir),
                        frames: 0,
                    };
                    ctx.request_repaint();
                    return;
                }
                Err(e) => launcher.open_error = Some(e),
            }
        }
        if launcher.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        app::screenshot_hook(
            &ctx,
            self.frames,
            &mut self.screenshot,
            &mut self.screenshot_requested,
            self.smoke_frames.is_none(),
        );
        self.frames += 1;
        if let Some(max) = self.smoke_frames {
            ctx.request_repaint();
            if self.frames >= max {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn on_exit(&mut self) {
        if let Screen::Editor(app) = &mut self.screen {
            eframe::App::on_exit(app.as_mut());
        }
    }
}

/// `TRINO_EDITOR_*` variables that set a preference instead of scripting
/// a run: where the recent projects are kept, the launcher first, update
/// checks off, how often unsaved edits are kept aside.
const PREFERENCES: &[&str] = &[
    "TRINO_EDITOR_RECENT",
    "TRINO_EDITOR_LAUNCHER",
    "TRINO_EDITOR_UPDATE",
    "TRINO_EDITOR_AUTOSAVE",
];

/// Whether a script drives this run: any other `TRINO_EDITOR_*` variable
/// is set (the hooks agents and tests use). A scripted run opens the same
/// scene every time, whatever a person had open last, and never looks for
/// updates.
pub fn scripted(vars: impl Iterator<Item = String>) -> bool {
    vars.into_iter()
        .any(|k| k.starts_with("TRINO_EDITOR_") && !PREFERENCES.contains(&k.as_str()))
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let start = start(&args, &|k| std::env::var(k).ok());
    scenes::set_interactive(!scripted(
        std::env::vars_os().map(|(k, _)| k.to_string_lossy().into_owned()),
    ));
    if let Start::Project(dir) = &start {
        let entered = launcher::check_project(dir).and_then(|d| enter_project(&d));
        if let Err(e) = entered {
            eprintln!("trino-editor: {e}");
            std::process::exit(2);
        }
    }
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: gpu_options(),
        viewport: egui::ViewportBuilder::default()
            .with_title("Trino Editor")
            .with_app_id("trino-editor")
            .with_icon(window_icon())
            .with_inner_size(window_size())
            .with_min_inner_size([960.0, 600.0]),
        ..Default::default()
    };
    // eframe's own loop (`eframe::run_native`) with a paced wait around it:
    // see `pacing`.
    let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event()
        .build()
        .map_err(eframe::Error::WinitEventLoop)?;
    let app = eframe::create_native(
        "Trino Editor",
        options,
        Box::new(move |cc| Ok(Box::new(Shell::new(cc, &start)))),
        &event_loop,
    );
    event_loop
        .run_app(&mut pacing::Paced::new(app))
        .map_err(eframe::Error::WinitEventLoop)
}

/// eframe's GPU setup, with what the views draw a scene by beyond it: 32
/// bits a pixel under the post stack (`PostSettings::precision`).
fn gpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup};
    let mut config = WgpuConfiguration::default();
    if let WgpuSetup::CreateNew(new) = &mut config.wgpu_setup {
        let base = new.device_descriptor.clone();
        new.device_descriptor = std::sync::Arc::new(move |adapter| {
            let mut device = base(adapter);
            device.required_features |= trino_platform_pc::PcRenderer::shared_features(adapter);
            device
        });
    }
    config
}

/// The window's icon (`assets/icon.png`, which `cargo xtask install` also
/// copies for the applications menu). Empty when it does not decode: the
/// system then shows its default.
fn window_icon() -> egui::IconData {
    let decode = || -> Option<egui::IconData> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(
            &include_bytes!("../assets/icon.png")[..],
        ))
        .read_info()
        .ok()?;
        let mut rgba = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut rgba).ok()?;
        (info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight)
            .then_some(egui::IconData {
                rgba,
                width: info.width,
                height: info.height,
            })
    };
    decode().unwrap_or_default()
}

impl Shell {
    /// The launcher, or the editor on the working directory (main has
    /// already changed into a `Start::Project`).
    fn new(cc: &eframe::CreationContext<'_>, start: &Start) -> Self {
        let render_state = cc
            .wgpu_render_state
            .clone()
            .expect("editor requires the wgpu backend");
        let screen = match start {
            Start::Launcher => {
                theme::install(&cc.egui_ctx);
                Screen::Launcher(Box::new(launcher::Launcher::from_env()))
            }
            // A person opening a project sees its name while it bakes; a
            // scripted run (hooks count frames from the editor's first)
            // opens at once, as it always did.
            Start::Project(dir) if scenes::interactive() => {
                theme::install(&cc.egui_ctx);
                Screen::Opening {
                    name: folder_name(dir),
                    frames: 0,
                }
            }
            Start::Project(_) | Start::Cwd => {
                Screen::Editor(Box::new(app::App::open(&cc.egui_ctx, render_state.clone())))
            }
        };
        Shell {
            screen,
            render_state,
            frames: 0,
            smoke_frames: std::env::var("TRINO_EDITOR_SMOKE_FRAMES")
                .ok()
                .and_then(|v| v.parse().ok()),
            screenshot: app::screenshot_from_env(),
            screenshot_requested: false,
            had_project: false,
            respawned: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start_with(args: &[&str], vars: &[(&str, &str)]) -> Start {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        start(&args, &|k| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    /// Hooks make a run scripted (the same scene every time, no update
    /// check); preferences and unrelated variables don't.
    #[test]
    fn a_hook_makes_the_run_scripted() {
        let run = |vars: &[&str]| scripted(vars.iter().map(|v| v.to_string()));
        assert!(!run(&[]));
        assert!(!run(&[
            "PATH",
            "TRINO_SIM",
            "TRINO_EDITOR_RECENT",
            "TRINO_EDITOR_UPDATE"
        ]));
        assert!(!run(&["TRINO_EDITOR_LAUNCHER"]));
        assert!(!run(&["TRINO_EDITOR_AUTOSAVE"]), "it asks before it closes");
        assert!(run(&["TRINO_EDITOR_SCREENSHOT"]));
        assert!(run(&["PATH", "TRINO_EDITOR_SMOKE_FRAMES"]));
        for hook in EDITOR_HOOKS {
            assert!(run(&[hook]), "{hook}");
        }
    }

    /// A scene of 32 bits a pixel is drawn as one in the views, wherever the
    /// GPU can (`Inspector › Post-processing › Precision`).
    #[test]
    fn the_views_draw_a_32_bit_scene_where_the_gpu_can() {
        use eframe::egui_wgpu::WgpuSetup;
        use eframe::wgpu;
        let WgpuSetup::CreateNew(new) = gpu_options().wgpu_setup else {
            panic!("eframe makes the device");
        };
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.flags = trino_platform_pc::renderer::headless_flags();
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()));
        let Ok(adapter) = adapter else {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "no adapter");
            return;
        };
        let device = (new.device_descriptor)(&adapter);
        let (device, queue) = pollster::block_on(adapter.request_device(&device)).unwrap();
        let r = trino_platform_pc::PcRenderer::with_device(
            device,
            queue,
            trino_platform_pc::SimProfile::Native,
        );
        let can = (adapter.features()).contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE);
        assert_eq!(r.post_packed(), can);
    }

    /// No project: the launcher; a project argument opens it; the old
    /// scene hooks still open the working directory; `--launcher` and
    /// `TRINO_EDITOR_LAUNCHER=1` force the launcher.
    #[test]
    fn start_picks_the_launcher_unless_a_project_or_a_scene_hook_says_otherwise() {
        assert_eq!(start_with(&[], &[]), Start::Launcher);
        assert_eq!(
            start_with(&["/games/my-game"], &[]),
            Start::Project("/games/my-game".into())
        );
        for hook in EDITOR_HOOKS {
            assert_eq!(start_with(&[], &[(hook, "x")]), Start::Cwd, "{hook}");
        }
        assert_eq!(
            start_with(&[], &[("TRINO_EDITOR_SCENE", "")]),
            Start::Launcher
        );
        // Window and capture hooks alone do not pick a project.
        for hook in [
            "TRINO_EDITOR_SIZE",
            "TRINO_EDITOR_SCREENSHOT",
            "TRINO_EDITOR_SMOKE_FRAMES",
            "TRINO_EDITOR_ECHO_LOG",
        ] {
            assert_eq!(start_with(&[], &[(hook, "1")]), Start::Launcher, "{hook}");
        }
        let scene = [("TRINO_EDITOR_SCENE", "scenes/x.scene.ron")];
        assert_eq!(start_with(&["--launcher"], &scene), Start::Launcher);
        assert_eq!(
            start_with(&[], &[("TRINO_EDITOR_LAUNCHER", "1"), scene[0]]),
            Start::Launcher
        );
        assert_eq!(
            start_with(&["."], &[("TRINO_EDITOR_LAUNCHER", "1")]),
            Start::Project(".".into()),
            "an explicit project wins"
        );
    }
}
