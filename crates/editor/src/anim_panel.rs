//! The **Animation** tab: preview and check the clips of any model with a
//! skeleton — clip list, play / pause / frame steps, a time scrubber and
//! speed, a crossfade toward a second clip with its weight (`AnimBlend`),
//! measurements per clip with warnings (stride speed and distance per
//! cycle, foot slide, foot under the floor, bounds), a ground grid, onion
//! skin, the color-slot palette and the PC / N64 / 3DS looks; and a
//! "console pose": the current pose baked into a static model.
//!
//! Issue #65 adds a **Graph** mode (`anim_graph_panel`: state machines and
//! blend spaces, `assets/anim/<name>.anim.ron`) and the clip's **events** (a lane under the scrubber, added
//! at the playhead, renamed, moved, removed) and **root motion** (extract
//! it at bake, carry the preview by the track, the foot slide carried by
//! it beside the constant-speed one). Both are manifest lines
//! (`events.<clip>`, `root_motion`): the watcher rebakes the model.
//!
//! The measurements and the pose export are `trino_asset_pipeline::anim`,
//! the same code `cargo xtask model inspect --anim` and `model pose` run.
//! What the tab changes ends in a file: the entity's clip and speed (Use on
//! entity → the scene), or the exported pose model (glTF + manifest).

use std::time::Instant;

use eframe::egui::{self, Pos2, Rect, RichText, Sense, Vec2};
use eframe::egui_wgpu::RenderState;
use trino_asset_pipeline::anim::{self, ClipMetrics, Limits};
use trino_core::{
    AnimRef, ClipId, Color, Material, Mesh, ModelId, ModelParams, Renderer, Transform3,
};
use trino_platform_pc::SimProfile;

use trino_core::anim::RootPose;

use crate::anim_graph_panel::{self as gp, GraphEdit};
use crate::app::{App, Cmd};
use crate::preview::Preview;
use crate::theme::{self, c, icon};

/// Clips (one clip, measured), Graph (an animation graph, played) or Face
/// (expressions, gaze and both tiers side by side, issue #397).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AnimMode {
    #[default]
    Clips,
    Graph,
    Face,
}

/// `TRINO_EDITOR_ANIM_GRAPH`: (graph, parameters, selection).
pub type GraphHook = (String, Vec<(String, f32)>, Option<String>);

/// The tab's state (what is previewed and how).
pub struct AnimPanel {
    pub mode: AnimMode,
    /// The graph open in Graph mode.
    pub graph: Option<crate::anim_graph_panel::GraphEdit>,
    /// The Face mode state (issue #397).
    pub face: Box<crate::anim_face_panel::FacePanel>,
    pub graph_error: Option<String>,
    /// The graph file that failed to open (it opens once it parses again).
    graph_failed: Option<String>,
    /// `TRINO_EDITOR_ANIM_GRAPH=<name>[:param=v,..]` and
    /// `TRINO_EDITOR_ANIM_SELECT`, applied once the graph is open.
    pub graph_hook: Option<GraphHook>,
    /// Logical path of the previewed model (`models/robot`).
    pub model: Option<String>,
    /// The selection the tab last followed (which entity or asset, and its
    /// animated model): a new selection brings its model here, and the
    /// tab's own picker holds until the selection changes again.
    followed: Option<String>,
    /// What is typed in the model picker's search box.
    model_filter: String,
    pub clip: Option<String>,
    /// Clips mode is playing.
    pub playing: bool,
    /// Graph mode is playing (its own flag: a one-shot clip ending in Clips
    /// mode must not pause the graph).
    pub graph_playing: bool,
    /// Seconds into the clip.
    pub time: f32,
    pub speed: f32,
    /// Crossfade toward this clip by this weight (0..1).
    pub blend: Option<(String, f32)>,
    /// Earlier frames drawn faded behind the pose (0 = off).
    pub ghosts: u8,
    pub grid: bool,
    /// Colors for the mesh's color slots 1..=4 (`ModelParams::palette`).
    pub palette: Option<[[u8; 3]; 4]>,
    pub profile: SimProfile,
    /// Name the console pose is exported under, and the model its default
    /// was made for (a name typed for it stays until the model changes).
    pub pose_name: String,
    pose_for: Option<String>,
    /// Measurements of the model's clips (cached per model and bake).
    pub metrics: Vec<ClipMetrics>,
    /// Move the preview by the clip's root track (root motion).
    pub follow_root: bool,
    /// Evaluate TMDL `HLPR` helper joints in the preview (toggle off to compare,
    /// issue #396).
    pub helpers: bool,
    /// Play TMDL `SPRG` spring chains over the previewed clip/graph (issue #399).
    pub springs_on: bool,
    /// Draw spring chains and body colliders in the 3D preview.
    pub springs_show: bool,
    /// Live spring state for the previewed model (64 moving joints = 16x4).
    /// (Boxed: the app moves by value.)
    pub springs: Box<trino_core::anim::Springs<64>>,
    /// Remaining duration (seconds) of the preview "Shake" impulse.
    pub spring_shake: f32,
    /// Model and generation the preview's `springs` state belongs to.
    spring_model: Option<(String, u64)>,
    /// Name of the event "Add at playhead" adds.
    pub new_event: String,
    /// Foot IK preview (issue #65): the ground under the model — a slope
    /// (degrees, rising forward) and a step under its left foot (m) — and
    /// whether IK runs where the previewed platform has it off (the N64).
    pub ik_ground: bool,
    pub ik_slope: f32,
    pub ik_step: f32,
    pub ik_force: bool,
    /// The IK pose the preview drew last (tests read it).
    pub ik_drawn: trino_core::anim::IkPose,
    metrics_key: Option<(String, u64)>,
    preview: Option<crate::preview::Preview>,
    /// The model the preview camera was last aimed at (an asset reload of
    /// the same model keeps the camera where the user left it).
    focused_model: Option<String>,
    /// The events of the clip being edited, as typed or dragged, until the
    /// manifest shows them (a drag must not write a file per frame).
    event_draft: Option<EventDraft>,
    /// The graph files of the model, read twice a second.
    graph_list: gp::GraphList,
    last: Instant,
}

/// A clip's events while they are being edited.
struct EventDraft {
    model: String,
    clip: String,
    list: Vec<(f32, String)>,
    /// The project generation when the edit was written: the draft goes
    /// once a rebake (or the manifest's own list) has caught up.
    committed: Option<u64>,
}

impl Default for AnimPanel {
    fn default() -> Self {
        AnimPanel {
            mode: AnimMode::Clips,
            graph: None,
            face: Default::default(),
            graph_error: None,
            graph_failed: None,
            graph_hook: None,
            model: None,
            followed: None,
            model_filter: String::new(),
            clip: None,
            playing: true,
            graph_playing: true,
            time: 0.0,
            speed: 1.0,
            blend: None,
            ghosts: 0,
            grid: true,
            palette: None,
            profile: SimProfile::Native,
            pose_name: String::new(),
            pose_for: None,
            metrics: Vec::new(),
            follow_root: true,
            helpers: true,
            springs_on: true,
            springs_show: true,
            springs: Box::new(trino_core::anim::Springs::new()),
            spring_shake: 0.0,
            spring_model: None,
            new_event: "foot_l".into(),
            ik_ground: false,
            ik_slope: 12.0,
            ik_step: 0.0,
            ik_force: false,
            ik_drawn: trino_core::anim::IkPose::NONE,
            metrics_key: None,
            preview: None,
            focused_model: None,
            event_draft: None,
            graph_list: Default::default(),
            last: Instant::now(),
        }
    }
}

impl AnimPanel {
    /// Dev hook `TRINO_EDITOR_ANIM=<model>:<clip>@<time>` (screenshots,
    /// tests): previews that clip, paused at that time.
    pub fn from_env() -> Self {
        let mut p = Self::from_hook(std::env::var("TRINO_EDITOR_ANIM").ok().as_deref());
        if let Ok(v) = std::env::var("TRINO_EDITOR_ANIM_VIEW") {
            p.apply_view(&v);
        }
        if let Ok(v) = std::env::var("TRINO_EDITOR_ANIM_GRAPH") {
            p.graph_hook = Some(Self::graph_spec(
                &v,
                std::env::var("TRINO_EDITOR_ANIM_SELECT").ok(),
            ));
            p.mode = AnimMode::Graph;
        }
        p
    }

    /// `<graph>[:param=v,param=v]` → (graph, params, selection).
    pub fn graph_spec(
        v: &str,
        select: Option<String>,
    ) -> (String, Vec<(String, f32)>, Option<String>) {
        let (name, rest) = v.split_once(':').unwrap_or((v, ""));
        let params = rest
            .split(',')
            .filter_map(|kv| kv.split_once('='))
            .filter_map(|(k, v)| Some((k.trim().to_string(), v.trim().parse().ok()?)))
            .collect();
        (name.to_string(), params, select)
    }

    /// Dev hook `TRINO_EDITOR_ANIM_VIEW=ghosts=3,blend=wave:0.5,look=n64,palette`.
    pub fn apply_view(&mut self, spec: &str) {
        for part in spec.split(',').map(str::trim) {
            match part.split_once('=') {
                Some(("ghosts", n)) => self.ghosts = n.parse().unwrap_or(0).min(6),
                Some(("blend", b)) => {
                    let (clip, w) = b.split_once(':').unwrap_or((b, "0.5"));
                    self.blend = Some((clip.to_string(), w.parse().unwrap_or(0.5)));
                }
                Some(("ik", v)) => {
                    // ik=<slope deg>[:<step m>][:force]
                    let mut it = v.split(':');
                    self.ik_ground = true;
                    self.ik_slope = it.next().and_then(|x| x.parse().ok()).unwrap_or(12.0);
                    self.ik_step = it.next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                    self.ik_force = it.next() == Some("force");
                }
                Some(("look", l)) => {
                    self.profile = match l {
                        "n64" => SimProfile::N64,
                        "3ds" => SimProfile::N3ds,
                        _ => SimProfile::Native,
                    }
                }
                _ if part == "palette" => {
                    self.palette = Some([
                        [230, 80, 80],
                        [80, 200, 120],
                        [80, 120, 230],
                        [240, 200, 60],
                    ])
                }
                _ => {}
            }
        }
    }

    /// `<model>:<clip>@<time>` (each part optional after the model).
    pub fn from_hook(hook: Option<&str>) -> Self {
        let mut p = AnimPanel::default();
        if let Some(v) = hook {
            let (model, rest) = v.split_once(':').unwrap_or((v, ""));
            let (clip, time) = rest.split_once('@').unwrap_or((rest, ""));
            p.model = Some(model.to_string());
            if !clip.is_empty() {
                p.clip = Some(clip.to_string());
            }
            if let Ok(t) = time.parse() {
                p.time = t;
                p.playing = false;
            }
        }
        p
    }

    /// The pose drawn: the graph's in Graph mode, else the clip at `time`,
    /// crossfaded when set.
    pub fn anim_ref(&self) -> Option<AnimRef> {
        if self.mode == AnimMode::Graph {
            return self.graph.as_ref().and_then(|g| g.pose());
        }
        let clip = ClipId::from_name(self.clip.as_deref()?);
        let a = AnimRef::new(clip, self.time);
        Some(match &self.blend {
            Some((b, w)) => a.blend_to(ClipId::from_name(b), self.time, *w),
            None => a,
        })
    }

    /// The current clip's measurements.
    pub fn current_metrics(&self) -> Option<&ClipMetrics> {
        let clip = self.clip.as_deref()?;
        self.metrics.iter().find(|m| m.name == clip)
    }

    /// Advance a playing clip by `dt` seconds (looping clips wrap).
    pub fn tick(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        let Some(m) = self.current_metrics() else {
            return;
        };
        let (d, looping) = (m.duration.max(1e-3), m.looping);
        self.time += dt * self.speed;
        if looping {
            self.time = self.time.rem_euclid(d);
        } else if self.time > d {
            self.time = d;
            self.playing = false;
        }
    }

    /// Names the graph picker currently lists (tests).
    #[cfg(test)]
    pub(crate) fn graph_list_names(&self) -> Vec<String> {
        self.graph_list.names()
    }

    /// The preview's camera (tests move it and see it stay).
    #[cfg(test)]
    pub(crate) fn preview_cam_mut(&mut self) -> Option<&mut crate::gizmo::OrbitCam> {
        self.preview.as_mut().map(|p| &mut p.cam)
    }

    /// Play or pause the clip. Playing a one-shot that has ended starts it
    /// over (it would stop again at once).
    pub fn toggle_play(&mut self) {
        if self.playing {
            self.playing = false;
            return;
        }
        if let Some(m) = self.current_metrics()
            && !m.looping
            && self.time >= m.duration - 1e-4
        {
            self.time = 0.0;
        }
        self.playing = true;
    }

    /// The selected state or transition of the open graph is removed
    /// (Delete in the tab): `true` when the key was handled.
    pub fn delete_selected(&mut self) -> bool {
        if !self.wants_delete() {
            return false;
        }
        let Some(g) = self.graph.as_mut() else {
            return false;
        };
        if g.delete_selected()
            && let Err(e) = g.save()
        {
            self.graph_error = Some(e);
        }
        true
    }

    /// Delete would remove something in the Graph mode (a state or a
    /// transition is selected): the app routes the key here, not to the
    /// scene's selection.
    pub fn wants_delete(&self) -> bool {
        self.mode == AnimMode::Graph && self.graph.as_ref().is_some_and(|g| g.can_delete())
    }

    /// Undo the open graph's last write (Ctrl+Z in the tab): `true` when
    /// the key was handled.
    pub fn undo_graph(&mut self) -> bool {
        if !self.wants_undo() {
            return false;
        }
        match self.graph.as_mut().map(|g| g.undo()) {
            Some(Err(e)) => self.graph_error = Some(e),
            _ => self.graph_error = None,
        }
        true
    }

    /// The Graph mode has an edit to take back.
    pub fn wants_undo(&self) -> bool {
        self.mode == AnimMode::Graph && self.graph.as_ref().is_some_and(|g| g.can_undo())
    }

    /// One frame forward (`+1`) or back (`-1`), paused.
    pub fn step(&mut self, dir: f32, fps: f32) {
        self.playing = false;
        let d = self.current_metrics().map_or(0.0, |m| m.duration);
        let f = (self.time * fps).round() + dir;
        self.time = (f / fps).clamp(0.0, d.max(0.0));
    }
}

/// The name a console pose of `model` is exported under unless one is typed:
/// `models/my_robot` -> `my-robot-pose` (lowercase letters, digits, `-`, `_`).
fn default_pose_name(model: &str) -> String {
    let base: String = model
        .trim_start_matches("models/")
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' => c,
            _ => '-',
        })
        .collect();
    format!("{base}-pose")
}

/// Events in time order (the manifest's order; equal times keep theirs).
fn sorted(list: &[(f32, String)]) -> Vec<(f32, String)> {
    let mut out = list.to_vec();
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    out
}

/// A drag or a typed value is over: the pointer let go, the keyboard left the
/// field, or the value was set outright (a screen reader, a test).
fn edit_ended(r: &egui::Response) -> bool {
    r.drag_stopped() || r.lost_focus() || (r.changed() && !r.dragged() && !r.has_focus())
}

/// When the onion skin's ghost `k` frames back stood in the clip: wrapped
/// around a loop (the ghosts of its first frames are its last), clamped to
/// the start of a one-shot.
fn ghost_time(time: f32, back: f32, duration: f32, looping: bool) -> f32 {
    let t = time - back;
    if looping && duration > 1e-3 {
        t.rem_euclid(duration)
    } else {
        t.max(0.0)
    }
}

/// The model picker gets a search box from this many animated models.
const MODEL_SEARCH_FROM: usize = 12;

/// Models with a skeleton and clips, by logical path.
fn animated(app: &App) -> Vec<String> {
    app.project
        .own_models()
        .filter(|m| m.joints > 0 && !m.clips.is_empty())
        .map(|m| m.logical.clone())
        .collect()
}

pub fn ui(app: &mut App, ui: &mut egui::Ui) {
    let models = animated(app);
    if models.is_empty() {
        theme::empty_state(
            ui,
            icon::PERSON_SIMPLE_WALK,
            "No animated models",
            "Models with a skeleton and clips show here (glTF skins or node animation)",
        );
        return;
    }
    // Follow what is selected when it is animated: the entity's model, or
    // the model picked in Assets.
    let (selected_model, selection) = match &app.asset_sel {
        Some(crate::app::AssetSel::Model(m)) => (Some(m.clone()), "asset".to_string()),
        Some(_) => (None, String::new()),
        None => (
            app.doc
                .sel
                .active()
                .as_ref()
                .and_then(|p| app.doc.scene.get(p))
                .and_then(|e| e.model.as_ref())
                .map(|m| m.path.clone()),
            format!("{:?}", app.doc.sel.active()),
        ),
    };
    // A selected model with nothing to play (no skeleton or no clips): the
    // tab keeps the last animated model and says so, or it reads as "the
    // tab shows another model than the one I picked".
    let still = selected_model.clone().filter(|m| !models.contains(m));
    // (A model the project could not load has another reason.)
    let still_loaded = still
        .as_ref()
        .is_some_and(|m| app.project.models.contains_key(m));
    let all = app.project.own_models().count();
    let still_models = all.saturating_sub(models.len());
    let selected_model = selected_model.filter(|m| models.contains(m));
    // (Another entity with the same model is a new selection too.)
    let following = selected_model.as_ref().map(|m| format!("{selection} {m}"));
    let a = &mut app.anim;
    if following != a.followed {
        a.followed = following;
        if let Some(m) = &selected_model
            && a.model.as_ref() != Some(m)
        {
            a.model = Some(m.clone());
            a.clip = None;
            a.blend = None;
            a.time = 0.0;
        }
    }
    if a.model.as_ref().is_none_or(|m| !models.contains(m)) {
        a.model = selected_model.clone().or_else(|| models.first().cloned());
        a.clip = None;
    }
    let model = a.model.clone().unwrap_or_default();
    let Some(asset) = app.project.models.get(&model) else {
        return;
    };
    let clips = asset.clips.clone();
    let clip_events = asset.events.clone();
    let root_motion = asset.root_motion.clone();
    let (tris, verts) = (asset.tris, asset.verts);
    let tmdl = asset.tmdl.clone();
    let (center, radius) = (asset.center, asset.radius);
    let generation = app.project.generation;
    let a = &mut app.anim;
    if a.clip.as_ref().is_none_or(|c| !clips.contains(c)) {
        a.clip = clips.first().cloned();
        a.time = 0.0;
    }
    if a.metrics_key != Some((model.clone(), generation)) {
        a.metrics = anim::all_metrics(&tmdl, &clips, Limits::default());
        a.metrics_key = Some((model.clone(), generation));
    }
    // A name typed for the pose stays while the same model is previewed.
    if a.pose_for.as_deref() != Some(model.as_str()) || a.pose_name.is_empty() {
        a.pose_name = default_pose_name(&model);
        a.pose_for = Some(model.clone());
    }
    let mesh = Mesh::from_tmdl(&tmdl).ok();
    let fps = mesh
        .as_ref()
        .and_then(|m| {
            a.clip
                .as_ref()
                .and_then(|c| m.find_clip(ClipId::from_name(c)))
        })
        .map_or(15.0, |c| c.fps);
    let dt = a.last.elapsed().as_secs_f32().min(0.1);
    a.last = Instant::now();
    // Graph mode has its own clock: the hidden clip's end must not reach it.
    if a.mode == AnimMode::Clips {
        a.tick(dt);
        if a.playing {
            ui.ctx().request_repaint();
        }
    }

    // ---- top: mode, model, clips, transport ----------------------------
    ui.horizontal(|ui| {
        for (m, label, glyph) in [
            (AnimMode::Clips, "Clips", icon::FILM_STRIP),
            (AnimMode::Graph, "Graph", icon::TREE_STRUCTURE),
            (AnimMode::Face, "Face", icon::EYE),
        ] {
            if ui
                .selectable_label(a.mode == m, format!("{glyph} {label}"))
                .clicked()
            {
                a.mode = m;
            }
        }
        // The model, in both modes (a graph belongs to one).
        let w = 180.0f32.min(ui.available_width() - 8.0);
        theme::fixed_width(ui, w, |ui| {
            egui::ComboBox::from_id_salt("anim-model")
                .selected_text(&model)
                .width(w)
                .truncate()
                .height(360.0)
                // The search box takes clicks: only a pick closes the list.
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| {
                    ui.set_min_width(260.0);
                    // A project with dozens of characters: type to find one.
                    if models.len() > MODEL_SEARCH_FROM {
                        ui.add(
                            egui::TextEdit::singleline(&mut a.model_filter)
                                .hint_text(format!("{} Search models...", icon::MAGNIFYING_GLASS))
                                .desired_width(f32::INFINITY),
                        )
                        .widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::TextEdit,
                                true,
                                "Search animated models",
                            )
                        });
                    } else {
                        a.model_filter.clear();
                    }
                    let words: Vec<String> = a
                        .model_filter
                        .split_whitespace()
                        .map(str::to_lowercase)
                        .collect();
                    let mut shown = 0;
                    for m in &models {
                        let lower = m.to_lowercase();
                        if !words.iter().all(|w| lower.contains(w)) {
                            continue;
                        }
                        shown += 1;
                        if ui.selectable_label(*m == model, m).clicked() {
                            a.model = Some(m.clone());
                            a.clip = None;
                            a.blend = None;
                            a.model_filter.clear();
                            ui.close();
                        }
                    }
                    if shown == 0 {
                        ui.weak("No animated model with that name");
                    }
                    if still_models > 0 {
                        ui.separator();
                        ui.weak(format!(
                            "{still_models} more model{} without clips {} not listed",
                            if still_models == 1 { "" } else { "s" },
                            if still_models == 1 { "is" } else { "are" },
                        ));
                    }
                })
                .response
                .on_hover_text(format!(
                    "{model}\nThe tab follows the model you select: an entity in the \
                     Hierarchy or a model in Assets"
                ))
                .widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Animated model")
                });
        });
    });
    if let Some(still) = &still {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(icon::INFO).color(c::WARN));
            let why = if still_loaded {
                "has no animation clips (its file has no skeleton or node animation)"
            } else {
                "is not loaded (not baked yet, or damaged: see the Console)"
            };
            ui.label(
                RichText::new(format!(
                    "The selected model, {still}, {why}. Showing {model}."
                ))
                .color(c::WARN),
            );
        });
    }
    if a.mode == AnimMode::Face {
        crate::anim_face_panel::ui(app, ui, &model, &tmdl, generation, dt);
        return;
    }
    if a.mode == AnimMode::Graph {
        let project_root = app.project.root.clone();
        let sounds = app.project.sounds.clone();
        graph_mode(
            app,
            ui,
            &model,
            &clips,
            &tmdl,
            &project_root,
            &sounds,
            generation,
            dt,
            center,
            radius,
        );
        return;
    }
    ui.horizontal_wrapped(|ui| {
        for clip in &clips {
            let on = a.clip.as_deref() == Some(clip.as_str());
            if ui
                .selectable_label(on, format!("{} {clip}", icon::FILM_STRIP))
                .clicked()
            {
                a.clip = Some(clip.clone());
                a.time = 0.0;
            }
        }
    });
    let duration = a.current_metrics().map_or(0.0, |m| m.duration);
    ui.horizontal(|ui| {
        if theme::named_icon_button(ui, icon::SKIP_BACK, "Previous frame").clicked() {
            a.step(-1.0, fps);
        }
        let (glyph, tip) = if a.playing {
            (icon::PAUSE, "Pause")
        } else {
            (icon::PLAY, "Play")
        };
        if theme::named_icon_button(ui, glyph, tip).clicked() {
            a.toggle_play();
        }
        if theme::named_icon_button(ui, icon::SKIP_FORWARD, "Next frame").clicked() {
            a.step(1.0, fps);
        }
        ui.spacing_mut().slider_width = (ui.available_width() - 160.0).clamp(40.0, 360.0);
        if ui
            .add(theme::view_slider(&mut a.time, 0.0..=duration.max(1e-3)).suffix(" s"))
            .on_hover_text("Time in the clip")
            .changed()
        {
            a.playing = false;
        }
        ui.label(
            RichText::new(format!("f {}", (a.time * fps).round() as i32))
                .monospace()
                .color(c::TEXT_WEAK),
        );
    });

    let events_now = a
        .clip
        .as_ref()
        .and_then(|c| clip_events.get(c))
        .cloned()
        .unwrap_or_default();
    if let Some(t) = event_lane(ui, a.time, duration, &events_now) {
        a.time = t;
        a.playing = false;
    }

    // ---- body: preview + controls -------------------------------------
    let avail = ui.available_rect_before_wrap();
    let wide = avail.width() >= 760.0;
    let side = 330.0f32.min(avail.width());
    let (view_rect, controls_rect) = if wide {
        (
            Rect::from_min_max(avail.min, Pos2::new(avail.max.x - side - 8.0, avail.max.y)),
            Rect::from_min_max(Pos2::new(avail.max.x - side, avail.min.y), avail.max),
        )
    } else {
        let h = (avail.height() * 0.45).max(120.0);
        (
            Rect::from_min_size(avail.min, Vec2::new(avail.width(), h)),
            Rect::from_min_max(Pos2::new(avail.min.x, avail.min.y + h + 8.0), avail.max),
        )
    };
    let render_state = app.render_state.clone();
    preview(app, ui, view_rect, render_state, &model, center, radius);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(controls_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    egui::ScrollArea::vertical()
        .id_salt("anim-controls")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.set_max_width(ui.available_width() - 10.0);
            controls(app, ui, &model, &clips, tris, verts);
            clip_meta(app, ui, &model, &clip_events, &root_motion);
        });
    ui.allocate_rect(avail, Sense::hover());
}

#[allow(clippy::too_many_arguments)]
fn preview(
    app: &mut App,
    ui: &mut egui::Ui,
    rect: Rect,
    render_state: RenderState,
    model: &str,
    center: [f32; 3],
    radius: f32,
) {
    let a = &mut app.anim;
    // What to draw, before the preview borrows the panel.
    let anim = a.anim_ref();
    let layered = match a.mode {
        AnimMode::Graph => a.graph.as_ref().and_then(|g| g.layered_pose()),
        _ => None,
    };
    let step = a
        .current_metrics()
        .map_or(0.1, |m| m.duration / m.frames.max(1) as f32);
    let (ghosts, grid, profile, time) = (a.ghosts, a.grid, a.profile, a.time);
    let (clip_len, clip_loops) = a
        .current_metrics()
        .map_or((0.0, false), |m| (m.duration, m.looping));
    // Root motion: the pose stands where its track has carried it.
    // Graph mode: no onion skin (an instance has no past), the root the
    // graph's motion carried. Clips mode: the clip's track at each ghost.
    let graph_mode = a.mode == AnimMode::Graph;
    let ghosts = if graph_mode { 0 } else { ghosts };
    let carry: Option<(RootPose, Vec<RootPose>)> = if graph_mode {
        a.graph.as_ref().map(|g| (g.carried, vec![g.carried]))
    } else if a.follow_root {
        let clip = a.clip.as_deref().map(ClipId::from_name);
        app.project.models.get(model).and_then(|m| {
            let meta = trino_core::anim::ClipMeta::from_tmdl(&m.tmdl)?;
            let g = meta.roots.root_of(clip?)?;
            let past = (0..=ghosts as i32)
                .map(|k| g.at((time - k as f32 * step * 2.0).max(0.0)))
                .collect();
            Some((g.at(time), past))
        })
    } else {
        None
    };
    let at = |k: usize| -> Transform3 {
        match &carry {
            Some((now, past)) => {
                let g = if k == 0 { *now } else { past[k] };
                Transform3 {
                    position: trino_core::Vec3::new(g.x, 0.0, g.z),
                    rotation: trino_core::Vec3::new(0.0, g.yaw, 0.0),
                    scale: trino_core::Vec3::ONE,
                }
            }
            None => Transform3::default(),
        }
    };
    let palette = a.palette.map(|p| p.map(|c| Color::rgb(c[0], c[1], c[2])));
    let p = Preview::ensure(&mut a.preview, &render_state, profile);
    let generation = app.project.generation;
    if p.uploaded.as_ref() != Some(&(model.to_string(), generation)) {
        app.project.upload_all(&mut p.renderer);
        // Aim the camera at a model once: a rebake of the same one (an
        // edited event, an agent's asset change) leaves the view alone.
        if a.focused_model.as_deref() != Some(model) {
            let c = trino_core::Vec3::new(center[0], center[1], center[2]);
            p.cam.focus(c, radius.max(0.3));
            a.focused_model = Some(model.to_string());
        }
        p.uploaded = Some((model.to_string(), generation));
    }
    let id = ModelId(trino_core::asset_id(model));
    let spring_key = (model.to_string(), generation);
    if a.spring_model.as_ref() != Some(&spring_key) {
        a.springs.reset();
        a.spring_shake = 0.0;
        a.spring_model = Some(spring_key);
    }
    let frame_dt = ui.input(|i| i.stable_dt).clamp(1.0 / 120.0, 0.05);
    let shake = if a.spring_shake > 0.0 {
        const TOTAL: f32 = 0.75;
        let t = TOTAL - a.spring_shake;
        let decay = (a.spring_shake / TOTAL).clamp(0.0, 1.0);
        a.spring_shake = (a.spring_shake - frame_dt).max(0.0);
        trino_core::Vec3::new(
            0.30 * (t * 28.0).sin() * decay,
            0.0,
            0.14 * (t * 19.0).cos() * decay,
        )
    } else {
        trino_core::Vec3::ZERO
    };
    let at_shaken = |k: usize| -> Transform3 {
        let mut t = at(k);
        if k == 0 {
            t.position += shake;
        }
        t
    };
    // Foot IK onto the preview's ground, by the previewed platform's tier.
    let ik = (a.ik_ground, a.ik_slope, a.ik_step, a.ik_force);
    let helpers_on = a.helpers;
    let springs_on = a.springs_on;
    let springs_show = a.springs_show;
    let mut springs = *a.springs;
    let tmdl = app.project.models.get(model).map(|m| m.tmdl.clone());
    let has_springs = tmdl
        .as_deref()
        .and_then(|t| Mesh::from_tmdl(t).ok())
        .is_some_and(|m| m.spring_rig().is_some());
    let ground = move |q: trino_core::Vec3| {
        // The model's left is +X: the step is under its left foot.
        q.z * ik.1.to_radians().tan() + if q.x > 0.0 { ik.2 } else { 0.0 }
    };
    let mut drawn = trino_core::anim::IkPose::NONE;
    // Where each joint is drawn (the mask picker and spring overlay in 3D).
    let mut joints_at: Vec<trino_core::Vec3> = Vec::new();
    let mut joints_w: Vec<trino_core::Mat34> = Vec::new();
    let mut drawn_world = trino_core::Mat34::IDENTITY;
    let (resp, proj) = p.show(
        ui,
        rect,
        grid,
        |r: &mut trino_platform_pc::PcRenderer, _| {
            let anim = match (
                anim,
                ik.0,
                tmdl.as_deref().and_then(|t| Mesh::from_tmdl(t).ok()),
            ) {
                (Some(a0), true, Some(mesh)) if mesh.ik_chains().is_some() => {
                    let chains = mesh.ik_chains().unwrap();
                    let mut w = [trino_core::Mat34::IDENTITY; trino_core::POSE_JOINTS];
                    mesh.pose_world(Some(a0), &mut w);
                    let foot = |l: usize| {
                        let m = w[chains.chain[l.min(chains.legs as usize - 1)][2] as usize];
                        trino_core::Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3])
                    };
                    let t = at_shaken(0);
                    let mm = trino_core::Mat34::from_rotation_scale_translation(
                        t.rotation, t.scale, t.position,
                    );
                    let caps = *r.caps();
                    let pose = trino_core::anim::FootIk {
                        force: ik.3,
                        ..Default::default()
                    }
                    .pose(&caps, &mm, [foot(0), foot(1)], |q| Some(ground(q)));
                    drawn = pose;
                    // The ground it stands on: a slab along the slope, the
                    // step's under the left foot.
                    let slab = |r: &mut trino_platform_pc::PcRenderer,
                                x: f32,
                                w: f32,
                                h: f32,
                                c: Color| {
                        r.draw_model(
                            ModelId(trino_core::asset_id("models/wall")),
                            &Transform3 {
                                position: trino_core::Vec3::new(
                                    x + t.position.x,
                                    h - 0.01,
                                    t.position.z,
                                ),
                                rotation: trino_core::Vec3::new(-ik.1.to_radians(), 0.0, 0.0),
                                scale: trino_core::Vec3::new(w, 0.02, 3.0),
                            },
                            Material::VertexLit,
                            &ModelParams::tinted(c),
                        );
                    };
                    slab(r, -0.75, 1.5, 0.0, Color::rgb(110, 150, 100));
                    slab(r, 0.75, 1.5, ik.2, Color::rgb(150, 130, 100));
                    Some(a0.with_ik(pose))
                }
                (a0, ..) => a0,
            };
            // A layered pose through the renderer's table: the previewed
            // look's tier folds it (the N64 look draws one layer of three
            // clips), with the IK the AnimRef got.
            let anim = match (layered, anim) {
                (Some(p), a0) => {
                    let ik = a0.map_or(trino_core::anim::IkPose::NONE, |x| x.ik);
                    Some(r.push_pose(&p.with_ik(ik)))
                }
                (None, a0) => a0,
            };
            // Helpers toggle (issue #396): when off, pose without `HLPR` and
            // push via `push_joint_pose` so the user can compare on vs off.
            let anim = if !helpers_on
                && let Some(mesh) = tmdl.as_deref().and_then(|t| Mesh::from_tmdl(t).ok())
                && mesh.helper_count() > 0
            {
                let mut w = [trino_core::Mat34::IDENTITY; trino_core::POSE_JOINTS];
                let n = match (layered, anim) {
                    (Some(p), a0) => {
                        let ik = a0.map_or(trino_core::anim::IkPose::NONE, |x| x.ik);
                        let table = [p.with_ik(ik)];
                        let slot = AnimRef {
                            pose: 1,
                            ..a0.unwrap_or_else(|| AnimRef::new(ClipId(0), 0.0))
                        };
                        mesh.without_helpers()
                            .with_poses(&table)
                            .pose_world(Some(slot), &mut w)
                    }
                    (None, a0) => mesh.without_helpers().pose_world(a0, &mut w),
                };
                r.push_joint_pose(id, &w[..n], None).or(anim)
            } else {
                anim
            };
            let t = at_shaken(0);
            let m =
                trino_core::Mat34::from_rotation_scale_translation(t.rotation, t.scale, t.position);
            drawn_world = m;
            // Springs (issue #399): step after graph, layers, foot IK and helpers.
            let anim = if springs_on && has_springs {
                r.pose_springs(id, anim, &m, &mut springs, frame_dt)
            } else {
                springs.reset();
                anim
            };
            // Onion skin: earlier frames, fainter the older.
            for k in (1..=ghosts as i32).rev() {
                let t = ghost_time(time, k as f32 * step * 2.0, clip_len, clip_loops);
                let alpha = (110.0 * (1.0 - k as f32 / (ghosts as f32 + 1.0))) as u8;
                r.draw_model(
                    id,
                    &at_shaken(k as usize),
                    Material::VertexLit,
                    &ModelParams {
                        tint: Color::rgba(160, 190, 255, alpha.max(20)),
                        anim: anim.map(|x| AnimRef { time: t, ..x }),
                        palette,
                        ..ModelParams::DEFAULT
                    },
                );
            }
            r.draw_model(
                id,
                &t,
                Material::VertexLit,
                &ModelParams {
                    anim,
                    palette,
                    ..ModelParams::DEFAULT
                },
            );
            // The joints as this renderer posed them (its table, its IK, its springs).
            let mut w = [trino_core::Mat34::IDENTITY; trino_core::POSE_JOINTS];
            let n = match anim {
                Some(a0) => r.pose_joints(id, &a0, &mut w),
                None => tmdl
                    .as_deref()
                    .and_then(|b| Mesh::from_tmdl(b).ok())
                    .map_or(0, |mesh| mesh.pose_world(None, &mut w)),
            };
            joints_w = w[..n].to_vec();
            joints_at = w[..n]
                .iter()
                .map(|j| m.transform_point(trino_core::Vec3::new(j.m[0][3], j.m[1][3], j.m[2][3])))
                .collect();
        },
    );
    *app.anim.springs = springs;
    app.anim.ik_drawn = drawn;
    if springs_show
        && let Some(mesh) = tmdl.as_deref().and_then(|t| Mesh::from_tmdl(t).ok())
        && let Some(rig) = mesh.spring_rig()
        && joints_w.len() >= rig.skel_joints()
    {
        springs_overlay(ui, &resp, &proj, &rig, &joints_w, &drawn_world);
    }
    if graph_mode
        && let Some(g) = app.anim.graph.as_mut()
        && g.mask_in_3d
        && g.layer > 0
    {
        mask_overlay(ui, &resp, &proj, g, &joints_at);
    }
    let delay = if (springs_on && has_springs) || app.anim.spring_shake > 0.0 {
        16
    } else {
        250
    };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(delay));
}

/// The mask picker in the 3D preview (issue #136): a dot on every joint
/// where the renderer posed it (lit when the selected layer's mask has it,
/// its name on hover); a click (not an orbit) toggles the nearest joint
/// within 12 px, Shift+click its subtree. The pick goes to the panel's
/// `mask_pick`, which the layer's controls apply (`mask_toggle`).
fn mask_overlay(
    ui: &egui::Ui,
    resp: &egui::Response,
    proj: &crate::gizmo::Proj,
    g: &mut crate::anim_graph_panel::GraphEdit,
    joints_at: &[trino_core::Vec3],
) {
    let li = g.layer - 1;
    let Some(layer) = g.def.layers.get(li) else {
        return;
    };
    let list = g.joint_list();
    let bits = trino_scene::anim::mask_bits(&layer.mask, &list).unwrap_or(0);
    let painter = ui.painter_at(resp.rect);
    let rest: Vec<Option<usize>> = list.iter().map(|j| j.parent).collect();
    let screen: Vec<Option<Pos2>> = joints_at.iter().map(|p| proj.project(*p)).collect();
    g.mask_points = screen.clone();
    for (j, s) in screen.iter().enumerate() {
        if let (Some(a), Some(Some(pj))) = (s, rest.get(j))
            && let Some(Some(b)) = screen.get(*pj)
        {
            painter.line_segment([*a, *b], (1.0, c::BORDER));
        }
    }
    let hover = resp.hover_pos();
    let nearest = |pos: Pos2| {
        screen
            .iter()
            .enumerate()
            .filter_map(|(j, s)| s.map(|q| (j, (q - pos).length())))
            .filter(|(_, d)| *d < 12.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(j, _)| j)
    };
    let hot = hover.and_then(nearest);
    for (j, s) in screen.iter().enumerate() {
        let Some(q) = s else {
            continue;
        };
        let on = j < 32 && bits & (1 << j) != 0;
        painter.circle_filled(
            *q,
            if hot == Some(j) { 6.0 } else { 4.5 },
            if on { c::ACCENT } else { c::BG3 },
        );
        painter.circle_stroke(*q, 4.5, (1.0, c::BG0));
        if hot == Some(j)
            && let Some(name) = g.joints.get(j)
        {
            painter.text(
                *q + Vec2::new(8.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                name,
                egui::FontId::proportional(11.0),
                c::TEXT,
            );
        }
    }
    if resp.clicked()
        && let Some(j) = resp.interact_pointer_pos().and_then(nearest)
    {
        g.mask_pick = Some((j, ui.input(|i| i.modifiers.shift)));
    }
}

/// Draw spring chains and body colliders (spheres and capsules) in the 3D
/// preview (issue #399).
fn springs_overlay(
    ui: &egui::Ui,
    resp: &egui::Response,
    proj: &crate::gizmo::Proj,
    rig: &trino_core::anim::SpringRig<'_>,
    joints: &[trino_core::Mat34],
    world: &trino_core::Mat34,
) {
    use trino_core::Vec3;
    use trino_core::anim::springs::SpringCollider;

    let painter = ui.painter_at(resp.rect);
    // Camera right vector (row 0 of view) for screen-space radius projection.
    let cam_right = Vec3::new(proj.view.m[0][0], proj.view.m[0][1], proj.view.m[0][2]);
    let world_scale = {
        let a = Vec3::new(world.m[0][0], world.m[1][0], world.m[2][0]);
        a.dot(a).sqrt().max(1e-6)
    };
    let screen_radius = |center: Vec3, r: f32| -> Option<(Pos2, f32)> {
        let p = proj.project(center)?;
        let edge = proj.project(center + cam_right * r)?;
        Some((p, (edge - p).length().max(2.0)))
    };

    // Colliders: green wire circles and capsules.
    let col_stroke = egui::Stroke::new(1.2, c::COLLIDER);
    let at_joint =
        |j: u8, off: Vec3| world.transform_point(joints[j as usize].transform_point(off));
    for i in 0..rig.collider_count() {
        match rig.collider(i) {
            Some(SpringCollider::Sphere {
                joint,
                offset,
                radius,
            }) => {
                if let Some((p, r)) = screen_radius(at_joint(joint, offset), radius * world_scale) {
                    painter.circle_stroke(p, r, col_stroke);
                }
            }
            Some(SpringCollider::Capsule {
                joint_a,
                offset_a,
                joint_b,
                offset_b,
                radius,
            }) => {
                let a = at_joint(joint_a, offset_a);
                let b = at_joint(joint_b, offset_b);
                let r_world = radius * world_scale;
                if let (Some((pa, ra)), Some((pb, rb))) =
                    (screen_radius(a, r_world), screen_radius(b, r_world))
                {
                    painter.circle_stroke(pa, ra, col_stroke);
                    painter.circle_stroke(pb, rb, col_stroke);
                    let dir = pb - pa;
                    let len = dir.length();
                    if len > 1.0 {
                        let perp = Vec2::new(-dir.y / len, dir.x / len);
                        painter.line_segment([pa + perp * ra, pb + perp * rb], col_stroke);
                        painter.line_segment([pa - perp * ra, pb - perp * rb], col_stroke);
                    }
                    painter.line_segment(
                        [pa, pb],
                        egui::Stroke::new(0.8, c::COLLIDER.gamma_multiply(0.5)),
                    );
                }
            }
            None => {}
        }
    }

    // Spring chains: cyan segments root-to-tip plus the final tail segment.
    let chain_stroke = egui::Stroke::new(1.8, c::ONE_WAY);
    for chain in rig.chains() {
        let mut pts: Vec<Pos2> = Vec::with_capacity(chain.joints().len() + 1);
        for &j in chain.joints() {
            let m = &joints[j as usize];
            let p = world.transform_point(Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3]));
            if let Some(sp) = proj.project(p) {
                pts.push(sp);
            }
        }
        if let Some(&last_j) = chain.joints().last() {
            let seg = chain.segment(chain.joints().len() - 1);
            let m = &joints[last_j as usize];
            let head = Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3]);
            let dir = m.transform_dir(seg.axis);
            let dlen = dir.dot(dir).sqrt().max(1e-6);
            let tip = world.transform_point(head + dir * (seg.length / dlen));
            if let Some(sp) = proj.project(tip) {
                pts.push(sp);
            }
        }
        for w in pts.windows(2) {
            painter.line_segment([w[0], w[1]], chain_stroke);
        }
        for &p in &pts {
            painter.circle_filled(p, 3.0, c::ONE_WAY);
        }
    }
}

/// Spring chains preview controls (issue #399): play with the clip, draw
/// chains & colliders, and Shake to test motion.
fn springs_ui(ui: &mut egui::Ui, a: &mut AnimPanel, chain_count: usize, collider_count: usize) {
    theme::component(ui, "anim-springs", icon::WIND, c::MODEL, "Springs", |ui| {
        if chain_count == 0 {
            ui.label(
                RichText::new(
                    "No spring chains: [models.<name>.springs] and [models.<name>.colliders]",
                )
                .size(11.0)
                .color(c::TEXT_FAINT),
            );
            return;
        }
        ui.checkbox(
            &mut a.springs_on,
            format!("Play springs ({chain_count} chains)"),
        )
        .on_hover_text("Simulate SPRG chains over the posed clip or graph");
        ui.checkbox(
            &mut a.springs_show,
            format!("Show chains & colliders ({collider_count})"),
        )
        .on_hover_text("Draw spring chains and body spheres/capsules in the 3D preview");
        ui.horizontal(|ui| {
            if ui
                .button(format!("{} Shake", icon::WIND))
                .on_hover_text("Shake the preview model to watch the spring chains react")
                .clicked()
            {
                a.springs_on = true;
                a.spring_shake = 0.75;
            }
            if ui
                .button(format!("{} Reset", icon::ARROW_COUNTER_CLOCKWISE))
                .on_hover_text("Reset spring tails back to the rest pose")
                .clicked()
            {
                a.springs.reset();
                a.spring_shake = 0.0;
            }
        });
    });
}

/// Helper joints toggle (issue #396): switch `HLPR` on or off to compare.
fn helpers_ui(ui: &mut egui::Ui, a: &mut AnimPanel, count: usize) {
    theme::component(
        ui,
        "anim-helpers",
        icon::SLIDERS,
        c::MODEL,
        "Helpers",
        |ui| {
            if count == 0 {
                ui.label(
                    RichText::new(
                        "No helper rules: [models.<name>.helpers] or humanoid_helpers = true",
                    )
                    .size(11.0)
                    .color(c::TEXT_FAINT),
                );
                return;
            }
            ui.checkbox(&mut a.helpers, format!("Apply helper joints ({count})"))
                .on_hover_text("Toggle HLPR twist/bend corrective rules on or off to compare");
        },
    );
}

/// The Foot IK preview's ground and tier (both modes).
fn ik_ui(ui: &mut egui::Ui, a: &mut AnimPanel, has_chains: bool) {
    theme::component(ui, "anim-ik", icon::FOOTPRINTS, c::MODEL, "Foot IK", |ui| {
        if !has_chains {
            ui.label(
                RichText::new("No IK chains: the manifest's ik = { left = [hip, knee, foot], .. }")
                    .size(11.0)
                    .color(c::TEXT_FAINT),
            );
            return;
        }
        ui.checkbox(&mut a.ik_ground, "Stand on uneven ground");
        theme::prop(ui, "Slope", |ui| {
            ui.add(theme::view_slider(&mut a.ik_slope, -30.0..=30.0).suffix("°"));
        });
        theme::prop(ui, "Step", |ui| {
            ui.add(theme::view_slider(&mut a.ik_step, -0.3..=0.3).suffix(" m"))
                .on_hover_text("Under the left foot");
        });
        ui.checkbox(&mut a.ik_force, "Force on the N64")
            .on_hover_text("Caps::anim_ik is off on the N64 (FootIk::force turns it on, at N64_COST.us_per_ik_draw)");
        let p = a.ik_drawn;
        let tier = if a.profile == SimProfile::N64 && !a.ik_force {
            "N64 look: IK off (the console's tier)".to_string()
        } else {
            format!(
                "feet {:+.3} / {:+.3} m",
                p.left as f32 / 1000.0,
                p.right as f32 / 1000.0
            )
        };
        ui.label(RichText::new(tier).monospace().color(c::TEXT_WEAK));
    });
}

fn controls(
    app: &mut App,
    ui: &mut egui::Ui,
    model: &str,
    clips: &[String],
    tris: usize,
    verts: usize,
) {
    // Write the previewed clip into the selected entity (the scene file).
    let a = &app.anim;
    let target = app.doc.sel.active().cloned().filter(|p| {
        app.doc
            .scene
            .get(p)
            .and_then(|e| e.model.as_ref())
            .is_some_and(|m| m.path == model)
    });
    if let (Some(path), Some(clip)) = (target, a.clip.clone()) {
        let speed = a.speed;
        if ui
            .button(format!("{}  Use on the selected entity", icon::CHECK))
            .on_hover_text("Sets its clip and speed in the scene")
            .clicked()
            && let Some(m) = app.doc.scene.get_mut(&path).and_then(|e| e.model.as_mut())
        {
            m.anim = Some(trino_scene::AnimComponent { clip, speed });
        }
    }
    let a = &mut app.anim;
    theme::component(ui, "anim-play", icon::TIMER, c::TEXT, "Playback", |ui| {
        theme::prop(ui, "Speed", |ui| {
            ui.add(theme::view_slider(&mut a.speed, 0.0..=3.0).suffix("×"));
        });
        theme::prop(ui, "Crossfade", |ui| {
            let shown = a
                .blend
                .as_ref()
                .map_or("off".to_string(), |(b, _)| b.clone());
            let w = ui.available_width();
            theme::fixed_width(ui, w, |ui| {
                egui::ComboBox::from_id_salt("anim-blend")
                    .selected_text(shown)
                    .width(w)
                    .truncate()
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(a.blend.is_none(), "off").clicked() {
                            a.blend = None;
                        }
                        for c in clips {
                            let on = a.blend.as_ref().is_some_and(|(b, _)| b == c);
                            if ui.selectable_label(on, c).clicked() {
                                let w = a.blend.as_ref().map_or(0.5, |(_, w)| *w);
                                a.blend = Some((c.clone(), w));
                            }
                        }
                    })
                    .response
                    .widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Crossfade to")
                    });
            });
        });
        if let Some((_, w)) = &mut a.blend {
            theme::prop(ui, "Weight", |ui| {
                ui.add(theme::view_slider(w, 0.0..=1.0))
                    .on_hover_text("0 = only the clip, 1 = only the crossfade target");
            });
        }
    });

    // Measurements of the current clip.
    let current = a.current_metrics().cloned();
    theme::component(
        ui,
        "anim-metrics",
        icon::FOOTPRINTS,
        c::OK,
        "Measurements",
        |ui| {
            let Some(m) = current else {
                ui.label(RichText::new("no clip").color(c::TEXT_FAINT));
                return;
            };
            let rows = [
                (
                    "Duration",
                    format!("{:.2} s · {} frames", m.duration, m.frames),
                ),
                ("Stride speed", format!("{:.2} m/s", m.speed)),
                ("Per cycle", format!("{:.2} m", m.distance_per_cycle)),
                ("Foot slide", format!("{:.1} cm", m.foot_slide * 100.0)),
                ("Lowest point", format!("{:.3} m", m.lowest)),
            ];
            let rows: Vec<(&str, String)> = rows
                .into_iter()
                .chain(m.root_foot_slide.map(|s| {
                    (
                        "Root motion",
                        format!("{:.2} m/cycle · slide {:.1} cm", m.root_distance, s * 100.0),
                    )
                }))
                .collect();
            for (k, v) in rows {
                theme::prop(ui, k, |ui| {
                    ui.add(egui::Label::new(RichText::new(v).monospace()).truncate());
                });
            }
            let f = ((a.time / m.duration.max(1e-3)) * (m.frames - 1) as f32).round() as usize;
            if let Some(b) = m.bounds.get(f.min(m.bounds.len().saturating_sub(1))) {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "bounds now {:.2}×{:.2}×{:.2} m",
                            b.max[0] - b.min[0],
                            b.max[1] - b.min[1],
                            b.max[2] - b.min[2]
                        ))
                        .size(11.0)
                        .color(c::TEXT_FAINT),
                    )
                    .truncate(),
                );
            }
            if m.warnings.is_empty() {
                ui.label(
                    RichText::new(format!("{} within the limits", icon::CHECK_CIRCLE)).color(c::OK),
                );
            }
            for w in &m.warnings {
                ui.label(RichText::new(format!("{} {w}", icon::WARNING)).color(c::WARN));
            }
            let advice = if m.root_motion {
                "Root motion: move the character by the clip's track (AnimGraphInstance::root_motion) \
                 and its planted feet stay put. Same numbers: cargo xtask model inspect <model> --anim"
                    .to_string()
            } else {
                format!(
                    "Move the character at {:.2} m/s so its planted feet stay put. \
                 Same numbers: cargo xtask model inspect <file> --anim",
                    m.speed
                )
            };
            ui.label(RichText::new(advice).size(11.0).color(c::TEXT_FAINT));
        },
    );

    let (chains, helper_count, spring_chains, spring_colliders) = app
        .project
        .models
        .get(model)
        .and_then(|m| Mesh::from_tmdl(&m.tmdl).ok())
        .map_or((false, 0, 0, 0), |m| {
            let (sc, col) = m
                .spring_rig()
                .map_or((0, 0), |r| (r.chain_count(), r.collider_count()));
            (m.ik_chains().is_some(), m.helper_count(), sc, col)
        });
    let a = &mut app.anim;
    ik_ui(ui, a, chains);
    helpers_ui(ui, a, helper_count);
    springs_ui(ui, a, spring_chains, spring_colliders);
    theme::component(ui, "anim-view", icon::EYE, c::TEXT, "View", |ui| {
        ui.checkbox(&mut a.grid, "Ground grid");
        theme::prop(ui, "Onion skin", |ui| {
            ui.add(theme::view_slider(&mut a.ghosts, 0..=6))
                .on_hover_text("Earlier frames drawn faded behind the pose");
        });
        let mut on = a.palette.is_some();
        if ui
            .checkbox(&mut on, "Palette (color slots)")
            .on_hover_text("Recolor the mesh's slots 1-4 (ModelParams::palette)")
            .changed()
        {
            a.palette = on.then_some([
                [230, 80, 80],
                [80, 200, 120],
                [80, 120, 230],
                [240, 200, 60],
            ]);
        }
        if let Some(pal) = &mut a.palette {
            ui.horizontal(|ui| {
                for c in pal.iter_mut() {
                    theme::color_rgb(ui, c);
                }
            });
        }
        ui.horizontal(|ui| {
            for (p, label) in [
                (SimProfile::Native, "PC look"),
                (SimProfile::N64, "N64 look"),
                (SimProfile::N3ds, "3DS look"),
            ] {
                if ui.selectable_label(a.profile == p, label).clicked() {
                    a.profile = p;
                }
            }
        });
    });

    theme::component(
        ui,
        "anim-pose",
        icon::CUBE,
        c::MODEL,
        "Console pose",
        |ui| {
            ui.label(
                RichText::new(
                    "Bake this pose into a static model: a console without skinning draws it \
                 (point the entity's N64 or 3DS variant at it).",
                )
                .size(11.5)
                .color(c::TEXT_FAINT),
            );
            theme::prop(ui, "Name", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut a.pose_name)
                        .desired_width(ui.available_width()),
                );
            });
            // The pose's budget: the same mesh, without its skeleton.
            let us = trino_core::perf::N64_COST.mesh_draw_us(verts as u32, tris as u32);
            crate::panels::inspector::budget_bar(
                ui,
                "N64 µs",
                us as f32,
                trino_core::perf::FRAME_30FPS_US as f32,
            );
            ui.label(
                RichText::new(format!("{tris} tris · {verts} vertices"))
                    .size(11.0)
                    .color(c::TEXT_FAINT),
            );
            let clip = a.clip.clone();
            if theme::primary_button(ui, format!("{}  Export pose", icon::DOWNLOAD_SIMPLE))
                .on_hover_text(format!(
                    "Same as: cargo xtask model pose {model} --clip {} --time {:.3} --name {}",
                    clip.as_deref().unwrap_or("-"),
                    a.time,
                    a.pose_name
                ))
                .clicked()
            {
                app.cmds.push(Cmd::ExportPose {
                    model: model.to_string(),
                    clip,
                    time: a.time,
                    name: a.pose_name.clone(),
                });
            }
        },
    );
}

/// Graph mode: the graph picker, the canvas over the preview, the
/// parameters and the selection beside them.
#[allow(clippy::too_many_arguments)]
fn graph_mode(
    app: &mut App,
    ui: &mut egui::Ui,
    model: &str,
    clips: &[String],
    tmdl: &[u8],
    root: &std::path::Path,
    sounds: &[String],
    generation: u64,
    dt: f32,
    center: [f32; 3],
    radius: f32,
) {
    let a = &mut app.anim;
    let graphs: Vec<gp::GraphEntry> = a.graph_list.get(root, model).to_vec();
    let open = |a: &mut AnimPanel, name: &str| match GraphEdit::open(root, name) {
        Ok(g) => {
            a.graph = Some(g);
            a.graph_error = None;
            a.graph_failed = None;
        }
        Err(e) => {
            // The picked file doesn't parse: no graph, and why.
            a.graph = None;
            a.graph_error = Some(e);
            a.graph_failed = Some(name.to_string());
        }
    };
    // The file that failed to open reads again once it is fixed.
    if let Some(name) = a.graph_failed.clone()
        && graphs.iter().any(|e| e.name == name && e.error.is_none())
    {
        open(a, &name);
    }
    if let Some((name, ..)) = a.graph_hook.clone()
        && a.graph.as_ref().is_none_or(|g| g.name != name)
    {
        open(a, &name);
    }
    if a.graph
        .as_ref()
        .is_some_and(|g| g.def.model_path() != model)
    {
        a.graph = None;
    }
    if a.graph.is_none()
        && a.graph_error.is_none()
        && let Some(first) = graphs.iter().find(|e| e.error.is_none()).or(graphs.first())
    {
        open(a, &first.name);
    }
    ui.horizontal(|ui| {
        let current = a
            .graph
            .as_ref()
            .map_or("none".to_string(), |g| format!("anim/{}", g.name));
        let w = 180.0f32.min(ui.available_width() - 8.0);
        let mut pick = None;
        theme::fixed_width(ui, w, |ui| {
            egui::ComboBox::from_id_salt("anim-graph")
                .selected_text(&current)
                .width(w)
                .truncate()
                .show_ui(ui, |ui| {
                    for e in &graphs {
                        let n = &e.name;
                        let text = match &e.error {
                            Some(_) => format!("anim/{n} (does not parse)"),
                            None => format!("anim/{n}"),
                        };
                        if ui
                            .selectable_label(current == format!("anim/{n}"), text)
                            .on_hover_text(e.error.clone().unwrap_or_default())
                            .clicked()
                        {
                            pick = Some(n.clone());
                        }
                    }
                })
                .response
                .widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Animation graph")
                });
        });
        if let Some(n) = pick {
            open(a, &n);
        }
        if ui
            .button(format!("{} New graph", icon::PLUS))
            .on_hover_text(format!(
                "Same as: cargo xtask anim new <name> --model {model}"
            ))
            .clicked()
        {
            let base = model.trim_start_matches("models/").replace('_', "-");
            let mut name = base.clone();
            let mut k = 2;
            while trino_scene::anim::graph_file(root, &name).exists() {
                name = format!("{base}-{k}");
                k += 1;
            }
            let def = trino_scene::anim::AnimGraphDef::starter(model, clips);
            match def.save(&trino_scene::anim::graph_file(root, &name)) {
                Ok(()) => {
                    a.graph_list.invalidate();
                    open(a, &name)
                }
                Err(e) => a.graph_error = Some(e),
            }
        }
        let (glyph, tip) = if a.graph_playing {
            (icon::PAUSE, "Pause")
        } else {
            (icon::PLAY, "Play")
        };
        if theme::named_icon_button(ui, glyph, tip).clicked() {
            a.graph_playing = !a.graph_playing;
        }
        if let Some(g) = &a.graph
            && let Some(inst) = &g.inst
        {
            let state = g.def.states.get(inst.state()).map_or("?", |s| s.0.as_str());
            let fade = inst
                .transition()
                .map(|(f, k)| {
                    format!(
                        " ← {} {:.0}%",
                        g.def.states.get(f).map_or("?", |s| s.0.as_str()),
                        k * 100.0
                    )
                })
                .unwrap_or_default();
            ui.label(
                RichText::new(format!("{state}{fade} · {:.2}", inst.clock()))
                    .monospace()
                    .color(c::TEXT_WEAK),
            );
        }
    });
    if let Some(e) = &a.graph_error {
        ui.label(RichText::new(format!("{} {e}", icon::WARNING)).color(c::WARN));
    }
    let Some(g) = a.graph.as_mut() else {
        theme::empty_state(
            ui,
            icon::TREE_STRUCTURE,
            "No graph for this model",
            "New graph writes assets/anim/<name>.anim.ron: one state per clip",
        );
        return;
    };
    let facts = trino_scene::anim::clip_facts(tmdl).ok();
    // The model's joints (layer masks) and its rest skeleton (the mask
    // picker), the fold report of the previewed look (issue #112).
    if let Some(m) = app.project.models.get(model)
        && g.joints != m.joint_names
    {
        g.joints = m.joint_names.clone();
        g.rest = Mesh::from_tmdl(tmdl)
            .ok()
            .map(|mesh| {
                let mut w = [trino_core::Mat34::IDENTITY; trino_core::POSE_JOINTS];
                let n = mesh.pose_world(None, &mut w);
                (0..n)
                    .map(|j| {
                        let m = &w[j].m;
                        (
                            trino_core::Vec3::new(m[0][3], m[1][3], m[2][3]),
                            mesh.joint_parent(j),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        g.mark_dirty();
    }
    g.folds = trino_scene::anim::fold_report(&g.def, a.profile.caps().anim_layers);
    g.poll_file();
    g.rebake(facts.as_deref(), sounds, generation);
    if let Some((name, params, select)) = a.graph_hook.clone()
        && g.name == name
        && g.inst.is_some()
    {
        for (k, v) in &params {
            g.set_param(k, *v);
        }
        if let Some(s) = &select {
            gp::select_spec(g, s);
        }
        a.graph_hook = None;
    }
    // Picking joints on the model holds the pose still: a target that
    // keeps walking away is hard to click.
    if a.graph_playing && !(g.mask_in_3d && g.layer > 0) {
        g.tick(dt * a.speed);
        ui.ctx().request_repaint();
    }

    let avail = ui.available_rect_before_wrap();
    let wide = avail.width() >= 760.0;
    let side = 330.0f32.min(avail.width());
    let (view_rect, controls_rect) = if wide {
        (
            Rect::from_min_max(avail.min, Pos2::new(avail.max.x - side - 8.0, avail.max.y)),
            Rect::from_min_max(Pos2::new(avail.max.x - side, avail.min.y), avail.max),
        )
    } else {
        let h = (avail.height() * 0.5).max(160.0);
        (
            Rect::from_min_size(avail.min, Vec2::new(avail.width(), h)),
            Rect::from_min_max(Pos2::new(avail.min.x, avail.min.y + h + 8.0), avail.max),
        )
    };
    let split = view_rect.min.y + view_rect.height() * 0.5;
    let canvas_rect = Rect::from_min_max(view_rect.min, Pos2::new(view_rect.max.x, split - 4.0));
    let preview_rect = Rect::from_min_max(Pos2::new(view_rect.min.x, split + 4.0), view_rect.max);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(canvas_rect));
    if gp::canvas(&mut child, canvas_rect, g)
        && let Err(e) = gp::layout_moved(g)
    {
        app.log.toast(crate::log::Level::Error, e);
    }
    let render_state = app.render_state.clone();
    preview(app, ui, preview_rect, render_state, model, center, radius);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(controls_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let mut changed = false;
    egui::ScrollArea::vertical()
        .id_salt("graph-controls")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.set_max_width(ui.available_width() - 10.0);
            if let Some(g) = app.anim.graph.as_mut() {
                changed = gp::controls(ui, g, clips);
            }
            let (chains, helper_count, spring_chains, spring_colliders) = app
                .project
                .models
                .get(model)
                .and_then(|m| Mesh::from_tmdl(&m.tmdl).ok())
                .map_or((false, 0, 0, 0), |m| {
                    let (sc, col) = m
                        .spring_rig()
                        .map_or((0, 0), |r| (r.chain_count(), r.collider_count()));
                    (m.ik_chains().is_some(), m.helper_count(), sc, col)
                });
            let a = &mut app.anim;
            ik_ui(ui, a, chains);
            helpers_ui(ui, a, helper_count);
            springs_ui(ui, a, spring_chains, spring_colliders);
            theme::component(ui, "graph-play", icon::TIMER, c::TEXT, "Playback", |ui| {
                ui.horizontal(|ui| {
                    for (p, label) in [
                        (SimProfile::Native, "PC look"),
                        (SimProfile::N64, "N64 look"),
                        (SimProfile::N3ds, "3DS look"),
                    ] {
                        if ui.selectable_label(a.profile == p, label).clicked() {
                            a.profile = p;
                        }
                    }
                });
                theme::prop(ui, "Speed", |ui| {
                    ui.add(theme::view_slider(&mut a.speed, 0.0..=3.0).suffix("×"));
                });
                if ui.button(format!("{} Restart", icon::ARROW_COUNTER_CLOCKWISE)).clicked()
                    && let Some(g) = a.graph.as_mut()
                {
                    g.restart();
                }
                ui.label(
                    RichText::new("Play a script without the editor: cargo xtask anim simulate <graph> --script s.ron")
                        .size(11.0)
                        .color(c::TEXT_FAINT),
                );
            });
        });
    if changed
        && let Some(g) = app.anim.graph.as_mut()
        && let Err(e) = g.save()
    {
        app.log.toast(crate::log::Level::Error, e);
    }
    ui.allocate_rect(avail, Sense::hover());
}

/// The current clip's events on a lane as wide as the scrubber: a tick per
/// event, the playhead, a click on an event jumps there. Returns the time
/// clicked.
fn event_lane(
    ui: &mut egui::Ui,
    time: f32,
    duration: f32,
    events: &[(f32, String)],
) -> Option<f32> {
    let w = ui.available_width().max(40.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 16.0), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 3.0, c::BG0);
    let x_of = |t: f32| {
        rect.min.x + 6.0 + (rect.width() - 12.0) * (t / duration.max(1e-3)).clamp(0.0, 1.0)
    };
    for (t, name) in events {
        let x = x_of(*t);
        let col = if name.starts_with("sfx:") {
            c::PLAY
        } else {
            c::ACCENT
        };
        p.line_segment(
            [
                Pos2::new(x, rect.min.y + 2.0),
                Pos2::new(x, rect.max.y - 2.0),
            ],
            (3.0, col),
        );
    }
    let x = x_of(time);
    p.line_segment(
        [Pos2::new(x, rect.min.y), Pos2::new(x, rect.max.y)],
        (1.0, c::TEXT),
    );
    let mut picked = None;
    if let Some(pos) = resp.hover_pos()
        && let Some((t, name)) = events.iter().find(|(t, _)| (x_of(*t) - pos.x).abs() < 5.0)
    {
        resp.clone().on_hover_text(format!("{name} at {t:.2} s"));
        if resp.clicked() {
            picked = Some(*t);
        }
    }
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Other,
            true,
            format!("{} events", events.len()),
        )
    });
    picked
}

/// The clip's metadata: its events (added at the playhead, moved,
/// renamed, removed) and root motion (extracted at bake; the preview
/// carried by the track). Each change writes the manifest.
fn clip_meta(
    app: &mut App,
    ui: &mut egui::Ui,
    model: &str,
    events: &std::collections::BTreeMap<String, Vec<(f32, String)>>,
    root_motion: &[String],
) {
    let a = &mut app.anim;
    let Some(clip) = a.clip.clone() else {
        return;
    };
    let duration = a.current_metrics().map_or(0.0, |m| m.duration);
    let generation = app.project.generation;
    // The list being edited, else the manifest's. A drag or typed text lives
    // in the draft; the manifest is written when the edit ends.
    let baked = events.get(&clip).cloned().unwrap_or_default();
    let manifest_list = baked.clone();
    if let Some(d) = &a.event_draft
        && (d.model != model
            || d.clip != clip
            || d.committed
                .is_some_and(|g| g != generation || sorted(&d.list) == baked))
    {
        a.event_draft = None;
    }
    let mut list = match &a.event_draft {
        Some(d) => d.list.clone(),
        None => baked,
    };
    let mut edited = false;
    let mut commit = false;
    theme::component(ui, "anim-events", icon::FLAG, c::ACCENT, "Events", |ui| {
        let mut remove = None;
        for (i, (t, name)) in list.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let r = ui
                    .add(
                        theme::drag(t)
                            .range(0.0..=duration)
                            .speed(0.01)
                            .suffix(" s"),
                    )
                    .on_hover_text("Seconds into the clip");
                edited |= r.changed();
                commit |= edit_ended(&r);
                let w = (ui.available_width() - 30.0).max(40.0);
                let r = ui
                    .add(egui::TextEdit::singleline(name).desired_width(w))
                    .on_hover_text("Event name; sfx:<sound> plays sounds/<sound>");
                edited |= r.changed();
                commit |= r.lost_focus();
                if theme::named_icon_button(ui, icon::TRASH, "Remove event").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            list.remove(i);
            edited = true;
            commit = true;
        }
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 120.0).max(40.0);
            ui.add(egui::TextEdit::singleline(&mut a.new_event).desired_width(w));
            if ui
                .button(format!("{} Add at {:.2} s", icon::PLUS, a.time))
                .on_hover_text("A timeline event at the playhead (the manifest's events.<clip>)")
                .clicked()
                && !a.new_event.trim().is_empty()
            {
                list.push((a.time, a.new_event.trim().to_string()));
                edited = true;
                commit = true;
            }
        });
        ui.label(
            RichText::new(
                "Events fire through the animation graph (AnimGraphInstance::events). \
                 sfx:<name> carries sounds/<name>.",
            )
            .size(11.0)
            .color(c::TEXT_FAINT),
        );
    });
    // An edit that ended where it began writes nothing.
    if commit && sorted(&list) == manifest_list {
        commit = false;
        edited = false;
        a.event_draft = None;
    }
    if edited || commit {
        // Rows keep their place while one is dragged (the rows' widgets are
        // keyed by position): the list is sorted when the edit ends.
        if commit {
            list = sorted(&list);
        }
        a.event_draft = Some(EventDraft {
            model: model.to_string(),
            clip: clip.clone(),
            list: list.clone(),
            committed: commit.then_some(generation),
        });
    }
    if commit {
        app.cmds.push(Cmd::SetClipEvents {
            model: model.to_string(),
            clip: clip.clone(),
            events: list,
        });
    }
    let a = &mut app.anim;
    let mut extracted = root_motion.contains(&clip);
    let mut toggled = false;
    theme::component(
        ui,
        "anim-root",
        icon::FOOTPRINTS,
        c::OK,
        "Root motion",
        |ui| {
            toggled = ui
                .checkbox(&mut extracted, "Extract at bake")
                .on_hover_text(
                    "The root's ground motion leaves the clip for a track (manifest root_motion)",
                )
                .changed();
            ui.add_enabled(
                extracted,
                egui::Checkbox::new(&mut a.follow_root, "Carry the preview by the track"),
            );
        },
    );
    if toggled {
        let mut clips: Vec<String> = root_motion
            .iter()
            .filter(|c| **c != clip)
            .cloned()
            .collect();
        if extracted {
            clips.push(clip);
        }
        app.cmds.push(Cmd::SetRootMotion {
            model: model.to_string(),
            clips,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(looping: bool) -> AnimPanel {
        let mut p = AnimPanel {
            clip: Some("walk".into()),
            ..AnimPanel::default()
        };
        p.metrics = vec![ClipMetrics {
            name: "walk".into(),
            duration: 1.0,
            frames: 9,
            looping,
            speed: 0.4,
            distance_per_cycle: 0.4,
            foot_slide: 0.0,
            lowest: 0.0,
            feet: vec![1, 2],
            root_motion: false,
            root_distance: 0.0,
            root_foot_slide: None,
            events: Vec::new(),
            bounds: Vec::new(),
            warnings: Vec::new(),
        }];
        p
    }

    #[test]
    fn playback_wraps_loops_clamps_one_shots_and_steps_frames() {
        let mut p = panel(true);
        p.speed = 2.0;
        p.tick(0.75);
        assert!(
            (p.time - 0.5).abs() < 1e-6,
            "1.5 s wraps to 0.5: {}",
            p.time
        );
        let mut once = panel(false);
        once.tick(3.0);
        assert_eq!(once.time, 1.0);
        assert!(!once.playing, "a one-shot stops at its end");
        // Frame steps pause and land on frames (8 fps).
        let mut s = panel(true);
        s.step(1.0, 8.0);
        assert!(!s.playing);
        assert_eq!(s.time, 0.125);
        s.step(-1.0, 8.0);
        s.step(-1.0, 8.0);
        assert_eq!(s.time, 0.0, "never before the start");
        s.time = 0.99;
        s.step(1.0, 8.0);
        assert_eq!(s.time, 1.0, "never past the end");
        // Paused, time stays.
        s.tick(1.0);
        assert_eq!(s.time, 1.0);
    }

    #[test]
    fn play_restarts_a_one_shot_that_has_ended() {
        let mut p = panel(false);
        p.tick(3.0);
        assert!(!p.playing && p.time == 1.0, "the one-shot ended");
        p.toggle_play();
        assert!(p.playing, "Play plays");
        assert_eq!(p.time, 0.0, "from the start, not stopping again at once");
        p.tick(0.25);
        assert!(p.playing && p.time == 0.25);
        p.toggle_play();
        assert!(!p.playing && p.time == 0.25, "Pause keeps the time");
        p.toggle_play();
        assert_eq!(p.time, 0.25, "and Play resumes there");
        // A loop has no end to restart from.
        let mut l = panel(true);
        l.playing = false;
        l.time = 1.0;
        l.toggle_play();
        assert_eq!(l.time, 1.0);
        // The graph's own flag is not the clip's.
        let mut g = panel(false);
        g.tick(3.0);
        assert!(!g.playing && g.graph_playing);
    }

    #[test]
    fn the_pose_name_default_is_a_valid_model_name() {
        assert_eq!(default_pose_name("models/robot"), "robot-pose");
        assert_eq!(default_pose_name("models/my_Robot 2"), "my-robot-2-pose");
        for m in ["models/a_b", "models/Strider", "models/x y"] {
            assert!(
                trino_asset_pipeline::manifest::edit::valid_name(&default_pose_name(m)),
                "{m}"
            );
        }
    }

    #[test]
    fn onion_ghosts_wrap_around_a_loop_and_stop_at_a_one_shots_start() {
        assert!((ghost_time(0.1, 0.3, 1.0, true) - 0.8).abs() < 1e-6);
        assert_eq!(ghost_time(0.1, 0.3, 1.0, false), 0.0);
        assert!((ghost_time(0.9, 0.3, 1.0, true) - 0.6).abs() < 1e-6);
        assert_eq!(ghost_time(0.5, 0.0, 0.0, true), 0.5, "no duration, no wrap");
    }

    #[test]
    fn delete_and_undo_in_graph_mode_act_on_the_graph() {
        let tmp = tempfile::tempdir().unwrap();
        let def = trino_scene::anim::AnimGraphDef::starter(
            "models/strider",
            &["idle".to_string(), "walk".to_string()],
        );
        def.save(&trino_scene::anim::graph_file(tmp.path(), "g"))
            .unwrap();
        let mut p = AnimPanel {
            graph: Some(GraphEdit::open(tmp.path(), "g").unwrap()),
            ..AnimPanel::default()
        };
        // Clips mode: the scene's selection owns Delete.
        p.graph.as_mut().unwrap().selected = Some(gp::Sel::State(1));
        assert!(!p.wants_delete() && !p.delete_selected());
        p.mode = AnimMode::Graph;
        assert!(p.wants_delete());
        assert!(p.delete_selected());
        assert!(!p.wants_delete(), "nothing selected now");
        let text = std::fs::read_to_string(trino_scene::anim::graph_file(tmp.path(), "g")).unwrap();
        let on_disk = trino_scene::anim::AnimGraphDef::from_ron(&text).unwrap();
        assert!(on_disk.state("walk").is_none(), "{text}");
        // Ctrl+Z brings the state back.
        assert!(p.wants_undo());
        assert!(p.undo_graph());
        assert!(p.graph.as_ref().unwrap().def.state("walk").is_some());
        assert!(!p.undo_graph(), "nothing left to undo");
    }

    #[test]
    fn the_pose_drawn_carries_the_crossfade() {
        let mut p = panel(true);
        p.time = 0.25;
        let a = p.anim_ref().unwrap();
        assert_eq!(a.clip, ClipId::from_name("walk"));
        assert!(a.blend.is_none());
        p.blend = Some(("run".into(), 0.3));
        let b = p.anim_ref().unwrap().blend.unwrap();
        assert_eq!(
            (b.clip, b.time, b.weight),
            (ClipId::from_name("run"), 0.25, 0.3)
        );
        p.clip = None;
        assert!(p.anim_ref().is_none());
    }

    #[test]
    fn the_hook_picks_a_model_clip_and_time() {
        let p = AnimPanel::from_hook(Some("models/robot:walk@0.4"));
        assert_eq!(p.model.as_deref(), Some("models/robot"));
        assert_eq!(p.clip.as_deref(), Some("walk"));
        assert_eq!(p.time, 0.4);
        assert!(!p.playing, "a given time pauses there");
        let mut v = AnimPanel::default();
        v.apply_view("ghosts=3, blend=wave:0.25, look=n64, palette, bogus");
        assert_eq!(v.ghosts, 3);
        assert_eq!(v.blend, Some(("wave".to_string(), 0.25)));
        assert_eq!(v.profile, SimProfile::N64);
        assert!(v.palette.is_some());
        let q = AnimPanel::from_hook(Some("models/robot"));
        assert!(q.clip.is_none() && q.playing);
        assert!(AnimPanel::from_hook(None).model.is_none());
    }
}
