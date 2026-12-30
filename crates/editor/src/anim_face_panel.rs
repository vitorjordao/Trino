//! Face panel of the **Animation** tab (issue #397, ADR 0117): when the
//! selected animated model has an `assets/art/<name>.face.ron`, shows one
//! slider per expression name, a 2D gaze pad, automatic life on/off, and
//! **both tiers side by side** (PC Joints left, N64/3DS Cells right).

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use eframe::egui_wgpu::RenderState;
use trino_asset_pipeline::model::MeshData;
use trino_asset_pipeline::{Manifest, Platform, face as pipeline_face};
use trino_core::math3d::Quat;
use trino_core::render3d::{DEFAULT_LIGHT, Light, Mesh};
use trino_core::{
    ExprId, Face, FaceRig, FaceTier, Mat34, Material, ModelId, ModelParams, Renderer, Shading,
    SpriteId, Vec3,
};
use trino_platform_pc::SimProfile;
use trino_scene::face::{self as scene_face, FaceDef};

use crate::app::App;
use crate::preview::Preview;
use crate::theme::{self, c, icon};

const PLATE_EYES: ModelId = ModelId(trino_core::asset_id("__editor/face-eyes-plate"));
const PLATE_MOUTH: ModelId = ModelId(trino_core::asset_id("__editor/face-mouth-plate"));

/// State of the Animation tab's Face mode.
pub struct FacePanel {
    /// Stem of the `.face.ron` loaded for the current model.
    pub face_name: Option<String>,
    /// Loaded definition, if the current model has one.
    pub def: Option<FaceDef>,
    /// Baked `TFAC` for the PC (poses + cells) and console (cells).
    tfac_pc: Option<Vec<u8>>,
    tfac_console: Option<Vec<u8>>,
    pub error: Option<String>,
    /// Live runtime state driving both previews.
    pub face: Face,
    /// Expression names (in authored order) and slider weights `0.0..=1.0`.
    pub weights: Vec<(String, f32)>,
    /// Normalized gaze pad coordinates `(yaw_frac, pitch_frac)` in `-1..=1`.
    pub gaze: [f32; 2],
    /// Automatic blinks and glances.
    pub life: bool,
    /// Console look shown on the right-hand preview (`N64` or `N3ds`).
    pub console_profile: SimProfile,
    pc_preview: Option<Preview>,
    console_preview: Option<Preview>,
    loaded_key: Option<(String, u64)>,
    focused: Option<String>,
    head_bounds: (Vec3, f32),
}

impl Default for FacePanel {
    fn default() -> Self {
        let mut face = Face::new(17);
        face.life(false);
        FacePanel {
            face_name: None,
            def: None,
            tfac_pc: None,
            tfac_console: None,
            error: None,
            face,
            weights: Vec::new(),
            gaze: [0.0, 0.0],
            life: false,
            console_profile: SimProfile::N64,
            pc_preview: None,
            console_preview: None,
            loaded_key: None,
            focused: None,
            head_bounds: (Vec3::new(0.0, 1.5, 0.0), 0.15),
        }
    }
}

impl FacePanel {
    /// Whether `model` has a matching `.face.ron` in `root`.
    pub fn find_for_model(root: &std::path::Path, model: &str) -> Option<(String, FaceDef)> {
        for (name, path) in scene_face::face_files(root) {
            if let Ok(def) = FaceDef::load(&path)
                && def.model_path() == model
            {
                return Some((name, def));
            }
        }
        None
    }

    fn reload(&mut self, root: &std::path::Path, model: &str, tmdl: &[u8]) {
        let same_model = self.loaded_key.as_ref().is_some_and(|(m, _)| m == model);
        let prev: std::collections::HashMap<String, f32> = if same_model {
            self.weights.drain(..).collect()
        } else {
            self.weights.clear();
            Default::default()
        };
        self.face_name = None;
        self.def = None;
        self.tfac_pc = None;
        self.tfac_console = None;
        self.error = None;

        let Some((name, def)) = Self::find_for_model(root, model) else {
            return;
        };
        // Collect every authored expression name in order (poses first, then cell-only names).
        let mut names: Vec<String> = def.poses.iter().map(|(n, _)| n.clone()).collect();
        for (n, _) in def.eyes.iter().chain(&def.mouth) {
            if !matches!(
                n.as_str(),
                "neutral" | "blink" | "look_l" | "look_r" | "look_u" | "look_d"
            ) && !names.contains(n)
            {
                names.push(n.clone());
            }
        }
        self.weights = names
            .into_iter()
            .map(|n| {
                let w = prev.get(&n).copied().unwrap_or(0.0);
                (n, w)
            })
            .collect();
        self.face_name = Some(name);

        let manifest = match Manifest::load(&root.join("assets/manifest.toml")) {
            Ok(m) => m,
            Err(e) => {
                self.error = Some(e);
                self.def = Some(def);
                return;
            }
        };
        match pipeline_face::bake(root, &manifest, Platform::Pc, &def) {
            Ok(Some(bytes)) => {
                if let Ok(rig) = FaceRig::parse(&bytes)
                    && let Ok(mesh) = Mesh::from_tmdl(tmdl)
                {
                    self.head_bounds = head_bounds(&mesh, &rig);
                }
                self.tfac_pc = Some(bytes);
            }
            Ok(None) => self.error = Some("model is not baked for PC".into()),
            Err(e) => self.error = Some(e),
        }
        if let Ok(Some(bytes)) = pipeline_face::bake(root, &manifest, Platform::N64, &def) {
            self.tfac_console = Some(bytes);
        }
        self.def = Some(def);
    }

    pub fn reset(&mut self) {
        for (_, w) in &mut self.weights {
            *w = 0.0;
        }
        self.gaze = [0.0, 0.0];
        self.face = Face::new(17);
        self.face.life(self.life);
    }

    /// Name of the active eye/mouth cell in `def` for the status line.
    pub fn active_cell_names(&self) -> (&'static str, String, String) {
        let tier = match self.console_profile {
            SimProfile::N3ds => "3DS",
            _ => "N64",
        };
        let Some(def) = &self.def else {
            return (tier, "—".into(), "—".into());
        };
        let rig_bytes = self.tfac_console.as_deref().or(self.tfac_pc.as_deref());
        let Some(rig) = rig_bytes.and_then(|b| FaceRig::parse(b).ok()) else {
            return (tier, "—".into(), "—".into());
        };
        let label = |cells: &[(String, String)], got: Option<SpriteId>| -> String {
            let Some(id) = got else {
                return "none".into();
            };
            cells
                .iter()
                .find(|(_, s)| SpriteId::from_path(s) == id)
                .map(|(n, _)| n.clone())
                .unwrap_or_else(|| "custom".into())
        };
        let eye = label(&def.eyes, self.face.cell_eyes(&rig));
        let mouth = label(&def.mouth, self.face.cell_mouth(&rig));
        (tier, eye, mouth)
    }
}

fn head_bounds(mesh: &Mesh<'_>, rig: &FaceRig<'_>) -> (Vec3, f32) {
    let head = rig.head_joint();
    let mut face_joints = vec![head];
    for s in 0..rig.face_joint_count() {
        if let Some((j, _)) = rig.face_joint(s) {
            face_joints.push(j);
        }
    }
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    let mut found = false;
    for i in 0..mesh.vertex_count {
        let on_head = mesh.joint_count() == 0
            || mesh
                .influences(i)
                .iter()
                .any(|&(j, w)| w > 0.1 && face_joints.contains(&j));
        if !on_head {
            continue;
        }
        let p = mesh.position(i);
        for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            lo[k] = lo[k].min(v);
            hi[k] = hi[k].max(v);
        }
        found = true;
    }
    if !found {
        let (c, r) = mesh.bounds().unwrap_or((rig.head_position(), 0.15));
        return (c, r.max(0.08));
    }
    let c = Vec3::new(
        (lo[0] + hi[0]) * 0.5,
        (lo[1] + hi[1]) * 0.5,
        (lo[2] + hi[2]) * 0.5,
    );
    let dx = (hi[0] - lo[0]) * 0.5;
    let dy = (hi[1] - lo[1]) * 0.5;
    let dz = (hi[2] - lo[2]) * 0.5;
    (c, (dx * dx + dy * dy + dz * dz).sqrt().max(0.06))
}

fn preview_plate(cx: f32, cy: f32, cz: f32, hw: f32, hh: f32, tex: SpriteId) -> Vec<u8> {
    let data = MeshData {
        positions: vec![
            [cx - hw, cy - hh, cz],
            [cx + hw, cy - hh, cz],
            [cx + hw, cy + hh, cz],
            [cx - hw, cy + hh, cz],
        ],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        colors: vec![[255, 255, 255, 255]; 4],
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        texture: Some(tex.0),
        indices: vec![0, 1, 2, 0, 2, 3],
        ..MeshData::default()
    };
    data.encode().expect("preview plate encodes")
}

/// Draw the Animation tab's Face mode.
#[allow(clippy::too_many_arguments)]
pub fn ui(app: &mut App, ui: &mut egui::Ui, model: &str, tmdl: &[u8], generation: u64, dt: f32) {
    let project_root = app.project.root.clone();
    let fp = &mut app.anim.face;
    let key = (model.to_string(), generation);
    if fp.loaded_key.as_ref() != Some(&key) {
        fp.reload(&project_root, model, tmdl);
        fp.loaded_key = Some(key);
    }

    if fp.def.is_none() {
        theme::empty_state(
            ui,
            icon::EYE,
            "No face file for this model",
            &format!(
                "Add assets/art/<name>.face.ron referencing \"{model}\" to preview expressions, \
                 gaze and both tiers side by side."
            ),
        );
        return;
    }

    if let Some(err) = fp.error.clone() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(icon::WARNING).color(c::WARN));
            ui.label(RichText::new(err).color(c::WARN));
        });
    }

    // Apply sliders, gaze and life to the runtime `Face`.
    fp.face.life(fp.life);
    for (name, w) in &fp.weights {
        fp.face.set(ExprId::from_name(name), *w);
    }
    if let Some(rig) = fp.tfac_pc.as_deref().and_then(|b| FaceRig::parse(b).ok()) {
        let (ly, lp) = rig.gaze_limits();
        let yaw = fp.gaze[0] * ly;
        let pitch = fp.gaze[1] * lp;
        if yaw.abs() > 1e-4 || pitch.abs() > 1e-4 {
            let dir = Quat::angle_axis(yaw, Vec3::new(0.0, 1.0, 0.0)).rotate(
                Quat::angle_axis(-pitch, Vec3::new(1.0, 0.0, 0.0)).rotate(Vec3::new(0.0, 0.0, 1.0)),
            );
            fp.face.look_dir(dir);
        } else {
            fp.face.look_ahead();
        }
        let head_world = Mat34::IDENTITY.mul(&rig.head_rest());
        fp.face.update(&rig, &head_world, dt.max(1.0 / 120.0));
        if fp.life {
            ui.ctx().request_repaint();
        }
    }

    // Split body: side-by-side previews (PC Joints | Console Cells) + controls.
    let avail = ui.available_rect_before_wrap();
    let wide = avail.width() >= 700.0;
    let side = 260.0f32.min(avail.width() * 0.42);
    let (views_rect, controls_rect) = if wide {
        (
            Rect::from_min_max(avail.min, Pos2::new(avail.max.x - side - 8.0, avail.max.y)),
            Rect::from_min_max(Pos2::new(avail.max.x - side, avail.min.y), avail.max),
        )
    } else {
        let h = (avail.height() * 0.44).max(110.0);
        (
            Rect::from_min_size(avail.min, Vec2::new(avail.width(), h)),
            Rect::from_min_max(Pos2::new(avail.min.x, avail.min.y + h + 8.0), avail.max),
        )
    };

    // Two tier previews side by side inside `views_rect`.
    let header_h = 18.0;
    let gap = 6.0;
    let half_w = ((views_rect.width() - gap) * 0.5).max(32.0);
    let left_col = Rect::from_min_size(views_rect.min, Vec2::new(half_w, views_rect.height()));
    let right_col = Rect::from_min_size(
        Pos2::new(views_rect.min.x + half_w + gap, views_rect.min.y),
        Vec2::new(half_w, views_rect.height()),
    );
    let left_view = Rect::from_min_max(
        Pos2::new(
            left_col.min.x,
            (left_col.min.y + header_h).min(left_col.max.y),
        ),
        left_col.max,
    );
    let right_view = Rect::from_min_max(
        Pos2::new(
            right_col.min.x,
            (right_col.min.y + header_h).min(right_col.max.y),
        ),
        right_col.max,
    );

    let (tier_name, eye_cell, mouth_cell) = app.anim.face.active_cell_names();
    ui.painter().text(
        Pos2::new(left_col.min.x + 2.0, left_col.min.y + 2.0),
        egui::Align2::LEFT_TOP,
        "PC (Joints)",
        egui::FontId::proportional(11.5),
        c::TEXT_WEAK,
    );
    ui.painter().text(
        Pos2::new(right_col.min.x + 2.0, right_col.min.y + 2.0),
        egui::Align2::LEFT_TOP,
        format!("{tier_name} (Cells: {eye_cell} / {mouth_cell})"),
        egui::FontId::proportional(11.5),
        c::TEXT_WEAK,
    );

    let render_state = app.render_state.clone();
    draw_tier_preview(app, ui, left_view, &render_state, model, true, generation);
    draw_tier_preview(app, ui, right_view, &render_state, model, false, generation);

    // Controls column.
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(controls_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    egui::ScrollArea::vertical()
        .id_salt("anim-face-controls")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.set_max_width((ui.available_width() - 8.0).max(80.0));
            controls(app, ui);
        });
    ui.allocate_rect(avail, Sense::hover());
}

fn draw_tier_preview(
    app: &mut App,
    ui: &mut egui::Ui,
    rect: Rect,
    render_state: &RenderState,
    model: &str,
    is_pc: bool,
    generation: u64,
) {
    if rect.width() < 16.0 || rect.height() < 16.0 {
        return;
    }
    let profile = if is_pc {
        SimProfile::Native
    } else {
        app.anim.face.console_profile
    };
    let face_copy = app.anim.face.face;
    let rig_bytes = if is_pc {
        app.anim.face.tfac_pc.clone()
    } else {
        app.anim
            .face
            .tfac_console
            .clone()
            .or_else(|| app.anim.face.tfac_pc.clone())
    };
    let (head_center, head_radius) = app.anim.face.head_bounds;
    let focused_same = app.anim.face.focused.as_deref() == Some(model);

    let slot = if is_pc {
        &mut app.anim.face.pc_preview
    } else {
        &mut app.anim.face.console_preview
    };
    let p = Preview::ensure(slot, render_state, profile);
    let upload_key = format!("face:{model}:{is_pc}");
    if p.uploaded.as_ref() != Some(&(upload_key.clone(), generation)) {
        app.project.upload_all(&mut p.renderer);
        // Upload small front plates for the console cells preview.
        if let Some(rig) = rig_bytes.as_deref().and_then(|b| FaceRig::parse(b).ok()) {
            let front_z = head_center.z + head_radius * 0.92;
            let eye_tex = rig
                .eye_cell(ExprId::from_name("neutral"))
                .unwrap_or(SpriteId(0));
            let mouth_tex = rig
                .mouth_cell(ExprId::from_name("neutral"))
                .unwrap_or(SpriteId(0));
            p.renderer.upload_mesh(
                PLATE_EYES,
                preview_plate(
                    head_center.x,
                    head_center.y + head_radius * 0.14,
                    front_z,
                    head_radius * 0.48,
                    head_radius * 0.20,
                    eye_tex,
                ),
            );
            p.renderer.upload_mesh(
                PLATE_MOUTH,
                preview_plate(
                    head_center.x,
                    head_center.y - head_radius * 0.28,
                    front_z,
                    head_radius * 0.28,
                    head_radius * 0.13,
                    mouth_tex,
                ),
            );
        }
        if !focused_same {
            p.cam.focus(head_center, head_radius.max(0.10));
            // Face the front (+Z).
            p.cam.yaw = 0.0;
            p.cam.pitch = 0.05;
        }
        p.uploaded = Some((upload_key, generation));
    }
    if !focused_same && !is_pc {
        app.anim.face.focused = Some(model.to_string());
    }

    let model_id = ModelId(trino_core::asset_id(model));
    let light = Light {
        dir: Vec3::new(-0.25, -0.35, -0.9),
        ambient: 0.45,
        ..DEFAULT_LIGHT
    };
    let _ = p.show(ui, rect, false, |r, _| {
        r.set_light(&light);
        if let Some(rig) = rig_bytes.as_deref().and_then(|b| FaceRig::parse(b).ok()) {
            let head_world = Mat34::IDENTITY.mul(&rig.head_rest());
            let anim = r.pose_face(model_id, None, &Mat34::IDENTITY, &rig, &face_copy);
            r.draw_model_matrix(
                model_id,
                &Mat34::IDENTITY,
                Material::VertexLit,
                &ModelParams {
                    anim,
                    ..ModelParams::DEFAULT
                },
            );
            if r.caps().face_tier == FaceTier::Cells {
                let plate_params = ModelParams {
                    shading: Shading::Unlit,
                    double_sided: true,
                    ..ModelParams::DEFAULT
                };
                r.draw_face_cells(
                    PLATE_EYES,
                    PLATE_MOUTH,
                    &head_world,
                    &rig,
                    &face_copy,
                    &plate_params,
                );
            }
        } else {
            r.draw_model_matrix(
                model_id,
                &Mat34::IDENTITY,
                Material::VertexLit,
                &ModelParams::DEFAULT,
            );
        }
    });
}

fn controls(app: &mut App, ui: &mut egui::Ui) {
    let fp = &mut app.anim.face;
    let face_title = fp.face_name.clone().unwrap_or_else(|| "face".into());

    // Header: life toggle, console tier selector, reset.
    theme::component(
        ui,
        "anim-face-opts",
        icon::EYE,
        c::TEXT,
        &face_title,
        |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut fp.life, "Automatic life");
                if ui.small_button("Reset").clicked() {
                    fp.reset();
                }
            });
            ui.horizontal(|ui| {
                ui.weak("Drawings:");
                for (p, label) in [(SimProfile::N64, "On N64"), (SimProfile::N3ds, "On 3DS")] {
                    if ui
                        .selectable_label(fp.console_profile == p, label)
                        .clicked()
                    {
                        fp.console_profile = p;
                    }
                }
            });
        },
    );

    // Gaze pad.
    theme::component(
        ui,
        "anim-face-gaze",
        icon::CROSSHAIR,
        c::TEXT,
        "Gaze",
        |ui| {
            ui.horizontal(|ui| {
                gaze_pad(ui, &mut fp.gaze);
                ui.vertical(|ui| {
                    ui.monospace(format!("yaw  {:+.0}%", fp.gaze[0] * 100.0));
                    ui.monospace(format!("pitch {:+.0}%", fp.gaze[1] * 100.0));
                    if ui.small_button("Center").clicked() {
                        fp.gaze = [0.0, 0.0];
                    }
                });
            });
        },
    );

    // Expression sliders.
    theme::component(
        ui,
        "anim-face-exprs",
        icon::SLIDERS_HORIZONTAL,
        c::TEXT,
        "Expressions",
        |ui| {
            if fp.weights.is_empty() {
                ui.weak("No expressions authored");
            }
            for (name, w) in &mut fp.weights {
                ui.horizontal(|ui| {
                    let label_w = 78.0;
                    ui.add_sized([label_w, 16.0], egui::Label::new(name.as_str()).truncate());
                    ui.spacing_mut().slider_width =
                        (ui.available_width() - 48.0).clamp(40.0, 140.0);
                    ui.add(theme::view_slider(w, 0.0..=1.0).max_decimals(2))
                        .widget_info(|| {
                            egui::WidgetInfo::slider(true, *w as f64, format!("Face {name}"))
                        });
                });
            }
        },
    );
}

/// Interactive 2D gaze pad in `-1..=1` (left = +yaw, up = +pitch).
fn gaze_pad(ui: &mut egui::Ui, gaze: &mut [f32; 2]) {
    let size = Vec2::splat(72.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Gaze pad"));
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let nx = ((pos.x - rect.center().x) / (rect.width() * 0.5)).clamp(-1.0, 1.0);
        let ny = ((rect.center().y - pos.y) / (rect.height() * 0.5)).clamp(-1.0, 1.0);
        // Screen right is character's right (-yaw); screen left is character's left (+yaw).
        *gaze = [-nx, ny];
    }
    let p = ui.painter();
    p.rect_filled(rect, 4.0, Color32::from_rgb(24, 26, 34));
    p.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, c::BORDER),
        egui::StrokeKind::Inside,
    );
    let mid = rect.center();
    p.line_segment(
        [Pos2::new(rect.min.x, mid.y), Pos2::new(rect.max.x, mid.y)],
        Stroke::new(1.0, Color32::from_rgb(55, 60, 74)),
    );
    p.line_segment(
        [Pos2::new(mid.x, rect.min.y), Pos2::new(mid.x, rect.max.y)],
        Stroke::new(1.0, Color32::from_rgb(55, 60, 74)),
    );
    let dot = Pos2::new(
        mid.x - gaze[0] * rect.width() * 0.45,
        mid.y - gaze[1] * rect.height() * 0.45,
    );
    p.circle_filled(dot, 4.5, c::ACCENT);
}
