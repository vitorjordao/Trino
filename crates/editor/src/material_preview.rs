//! A material at its real size (issue #362, ADR 0119): on a floor, a column, a
//! ball and the outside corner of a wall, with a figure of 1.8 m and a metre
//! rule beside them, turned with the mouse, under a neutral light or the open
//! scene's, as the PC and the consoles draw it. Under the thumbnail in the
//! material's page of the Inspector, or in a window of its own.
//!
//! The shapes are unwrapped in meters, one repeat of the texture to one meter
//! unless "Repeat" says otherwise, so a brick is the size it will have on a
//! wall unwrapped the same way.

use std::f32::consts::{PI, TAU};

use eframe::egui::{self, Rect, RichText, Vec2};
use trino_asset_pipeline::{MeshData, Primitive, Shape as Solid};
use trino_core::{
    Color, Light, Mat34, Material, ModelId, ModelParams, Quat, Renderer, ShadowCast, ShadowPlane,
    Vec3,
};
use trino_platform_pc::SimProfile;
use trino_scene::{Entity, MaterialDef, ModelComponent, Scene, Target};

use crate::app::App;
use crate::preview::Preview;
use crate::theme::{self, c, icon};
use crate::viewport::{Reading, Space, SurfaceView, show_legend, surface_button};

const SHAPE: &str = "__editor/material/shape";
const SCALE: ModelId = ModelId(trino_core::asset_id("__editor/material/scale"));

/// How tall the figure is, meters.
pub const FIGURE: f32 = 1.8;
/// How tall the rule is, a meter of each color, and a band of it: ten
/// centimeters.
const RULE: f32 = 2.0;
const BAND: f32 = 0.1;
/// Meters to one repeat of the texture.
pub const REPEATS: [f32; 5] = [0.25, 0.5, 1.0, 2.0, 4.0];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    Plane,
    #[default]
    Cylinder,
    Sphere,
    Corner,
}

impl Shape {
    pub const ALL: [Shape; 4] = [Shape::Plane, Shape::Cylinder, Shape::Sphere, Shape::Corner];

    pub fn label(self) -> &'static str {
        match self {
            Shape::Plane => "Plane",
            Shape::Cylinder => "Cylinder",
            Shape::Sphere => "Sphere",
            Shape::Corner => "Corner",
        }
    }

    fn says(self) -> &'static str {
        match self {
            Shape::Plane => "A floor of 3 x 3 m",
            Shape::Cylinder => "A column of 2 m, two meters around",
            Shape::Sphere => "A ball four meters around",
            Shape::Corner => "The outside corner of a wall, 2.5 m high",
        }
    }

    /// Where the figure stands, clear of the shape (on the floor).
    fn beside(self) -> Vec3 {
        match self {
            Shape::Plane => Vec3::new(-0.7, 0.0, 0.5),
            Shape::Cylinder => Vec3::new(-0.75, 0.0, 0.0),
            Shape::Sphere => Vec3::new(-1.1, 0.0, 0.0),
            Shape::Corner => Vec3::new(-1.45, 0.0, -0.7),
        }
    }

    /// The shape, its texture a repeat to `repeat` meters. (Around the column
    /// and the ball a whole number of meters: no seam where they close.)
    pub fn mesh(self, repeat: f32, textured: bool) -> MeshData {
        let mut mesh = Builder::new(repeat);
        match self {
            Shape::Plane => mesh.wall(
                Vec3::new(-1.5, 0.0, -1.5),
                Vec3::new(3.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 3.0),
                0.0,
            ),
            Shape::Cylinder => {
                let (r, h) = (1.0 / PI, 2.0);
                mesh.grid(32, 8, |s, t| {
                    let (sin, cos) = (s * TAU).sin_cos();
                    let out = Vec3::new(sin, 0.0, -cos);
                    let at = out * r + Vec3::new(0.0, t * h, 0.0);
                    (at, out, [s * 2.0, (1.0 - t) * h])
                });
                mesh.grid(32, 1, |s, t| {
                    // (The cap: a ring that closes on its middle.)
                    let (sin, cos) = (s * TAU).sin_cos();
                    let at = Vec3::new(sin, 0.0, -cos) * (r * (1.0 - t));
                    let uv = [at.x, -at.z];
                    (at + Vec3::new(0.0, h, 0.0), Vec3::new(0.0, 1.0, 0.0), uv)
                });
            }
            Shape::Sphere => {
                let r = 2.0 / PI;
                mesh.grid(48, 24, |s, t| {
                    let ((sin, cos), (ring, up)) = ((s * TAU).sin_cos(), (t * PI).sin_cos());
                    let out = Vec3::new(ring * sin, -up, -ring * cos);
                    let at = out * r + Vec3::new(0.0, r, 0.0);
                    (at, out, [s * 4.0, (1.0 - t) * 2.0])
                });
            }
            Shape::Corner => {
                let up = Vec3::new(0.0, 2.5, 0.0);
                // The texture goes on around the edge.
                let (ahead, side) = (Vec3::new(2.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 2.0));
                mesh.wall(Vec3::new(-1.0, 0.0, -1.0), ahead, up, 0.0);
                mesh.wall(Vec3::new(1.0, 0.0, -1.0), side, up, 2.0);
                mesh.wall(Vec3::new(-1.0, 2.5, -1.0), ahead, side, 0.0);
            }
        }
        let mut data = mesh.data;
        // (The material says its texture; this only keeps the coordinates.)
        data.texture = textured.then(|| trino_core::asset_id("__editor/material/white"));
        data
    }
}

fn vec3([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

/// Patches seen from outside: `s` goes right and `t` up.
struct Builder {
    data: MeshData,
    repeat: f32,
}

impl Builder {
    fn new(repeat: f32) -> Builder {
        Builder {
            data: MeshData::default(),
            repeat,
        }
    }

    fn grid(&mut self, cols: u32, rows: u32, at: impl Fn(f32, f32) -> (Vec3, Vec3, [f32; 2])) {
        let first = self.data.positions.len() as u32;
        for j in 0..=rows {
            for i in 0..=cols {
                let (p, n, uv) = at(i as f32 / cols as f32, j as f32 / rows as f32);
                self.data.positions.push([p.x, p.y, p.z]);
                self.data.normals.push([n.x, n.y, n.z]);
                self.data.colors.push([255; 4]);
                self.data.uvs.push(uv.map(|v| v / self.repeat));
            }
        }
        let place = |k: u32| vec3(self.data.positions[k as usize]);
        for j in 0..rows {
            for i in 0..cols {
                let o = first + j * (cols + 1) + i;
                let (up, right) = (o + cols + 1, o + 1);
                for [a, b, c] in [[o, up, up + 1], [o, up + 1, right]] {
                    // (A pole's are flat.)
                    let n = (place(b) - place(a)).cross(place(c) - place(a));
                    if n.dot(n) > 1e-12 {
                        self.data.indices.extend([a, b, c]);
                    }
                }
            }
        }
    }

    /// A flat piece from its bottom left, cut up for the looks that light and
    /// fog by the vertex; its texture starts `from` meters along.
    fn wall(&mut self, corner: Vec3, right: Vec3, up: Vec3, from: f32) {
        let (w, h) = (right.dot(right).sqrt(), up.dot(up).sqrt());
        let n = up.cross(right);
        let n = n * (1.0 / n.dot(n).sqrt());
        self.grid(8, 8, |s, t| {
            let uv = [from + s * w, (1.0 - t) * h];
            (corner + right * s + up * t, n, uv)
        });
    }
}

/// The figure and the rule beside it, feet at the origin.
pub fn scale_mesh() -> MeshData {
    let mut all = MeshData::default();
    let mut add = |shape: Solid, color: [u8; 4], at: [f32; 3]| {
        let part = Primitive {
            shape,
            color,
            segments: 16,
            ..Primitive::default()
        };
        let part = part.build();
        let first = all.positions.len() as u32;
        let moved = |p: &[f32; 3]| [p[0] + at[0], p[1] + at[1], p[2] + at[2]];
        all.positions.extend(part.positions.iter().map(moved));
        all.normals.extend(part.normals);
        all.colors.extend(part.colors);
        all.indices.extend(part.indices.iter().map(|i| i + first));
    };
    let skin = [150, 152, 160, 255];
    let limb = |radius, height| Solid::Capsule { radius, height };
    for x in [-0.1, 0.1] {
        add(limb(0.08, 0.92), skin, [x, 0.46, 0.0]);
        add(limb(0.05, 0.66), skin, [x * 2.5, 1.12, 0.0]);
    }
    let chest = [0.36, 0.6, 0.2];
    add(Solid::Box { size: chest }, skin, [0.0, 1.16, 0.0]);
    add(limb(0.05, 0.2), skin, [0.0, 1.5, 0.0]);
    add(
        Solid::Sphere { radius: 0.12 },
        skin,
        [0.0, FIGURE - 0.12, 0.0],
    );
    for band in 0..(RULE / BAND).round() as u32 {
        let y = BAND * (band as f32 + 0.5);
        let color = match band % 2 {
            0 if y < 1.0 => [200, 52, 44, 255],
            0 => [40, 92, 196, 255],
            _ => [240, 240, 236, 255],
        };
        let size = [0.06, BAND, 0.03];
        add(Solid::Box { size }, color, [-0.5, y, 0.0]);
    }
    all
}

/// What the preview shows, and its renderer.
pub struct MaterialPreview {
    pub preview: Option<Preview>,
    pub shape: Shape,
    pub profile: SimProfile,
    /// Lit as the open scene, else by a plain white light.
    pub scene_light: bool,
    /// The figure and the rule.
    pub scale: bool,
    pub repeat: f32,
    pub surface: SurfaceView,
    reading: Reading,
    /// In a window of its own.
    pub window: bool,
    /// The material last shown.
    pub shown: Option<String>,
    /// Pictures drawn.
    pub drawn: u32,
    /// Where the picture is, for tests.
    #[cfg(test)]
    pub place: Option<Rect>,
    mesh: Option<(Shape, f32, bool)>,
}

impl Default for MaterialPreview {
    fn default() -> Self {
        MaterialPreview {
            preview: None,
            shape: Shape::default(),
            profile: SimProfile::Native,
            scene_light: false,
            scale: true,
            repeat: 1.0,
            surface: SurfaceView::default(),
            reading: Reading::default(),
            window: false,
            shown: None,
            drawn: 0,
            #[cfg(test)]
            place: None,
            mesh: None,
        }
    }
}

/// The sprites `def` samples.
fn textures(def: &MaterialDef) -> Vec<String> {
    let detail = def.detail.as_ref().map(|d| &d.texture);
    let mask = def.liquid.as_ref().map(|l| &l.mask);
    let all = [def.texture.as_ref(), detail, mask];
    all.into_iter().flatten().cloned().collect()
}

/// Whether `def` changes by itself.
fn moves(def: &MaterialDef) -> bool {
    def.water.is_some() || def.liquid.is_some() || def.uv_scroll != (0.0, 0.0)
}

fn target_of(profile: SimProfile) -> Target {
    match profile {
        SimProfile::N64 => Target::N64,
        SimProfile::N3ds => Target::N3ds,
        SimProfile::Web => Target::Web,
        _ => Target::Pc,
    }
}

/// What the preview's renderer holds of the project: the material's textures
/// and the open scene's LUT.
fn upload_key(textures: &[String], grading: Option<&str>) -> String {
    let lut = grading.unwrap_or_default();
    format!("material:{}|{lut}", textures.join(","))
}

/// The preview of `logical` with its controls, `height` tall.
pub fn show(app: &mut App, ui: &mut egui::Ui, logical: &str, height: f32) {
    let Some(def) = app.lib.materials.get(logical) else {
        theme::empty_state(ui, icon::PALETTE, "Material not found", logical);
        return;
    };
    let textures = textures(def);
    let moving = moves(def);
    let (env, time) = (app.doc.scene.environment.clone(), app.water_time());

    let v = &mut app.material_preview;
    v.shown = Some(logical.to_string());
    controls(v, ui);
    let size = Vec2::new(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());

    #[cfg(test)]
    {
        v.place = Some(rect);
    }

    let rs = app.render_state.clone();
    let fresh = v.preview.as_ref().is_none_or(|p| p.profile != v.profile);
    let p = Preview::ensure(&mut v.preview, &rs, v.profile);
    if fresh {
        v.mesh = None;
        let figure = scale_mesh().encode().expect("the figure bakes");
        p.renderer.upload_mesh(SCALE, figure);
        // From ahead and the right, both walls of the corner in sight.
        let target = Vec3::new(-0.3, 0.95, 0.0);
        p.cam.look_from(target + Vec3::new(2.6, 1.3, -3.6), target);
        p.cam = p.cam.settled();
    }
    let grading = env.post.as_ref().and_then(|p| p.grading.clone());
    let key = (
        upload_key(&textures, grading.as_deref()),
        app.project.generation,
    );
    if p.uploaded.as_ref() != Some(&key) {
        // (Its own sprites and the scene's grading, never all of a project's.)
        let needed: Vec<String> = textures.iter().cloned().chain(grading).collect();
        app.project.upload_some(&mut p.renderer, &needed);
        app.project
            .upload_platform_some(&mut p.renderer, target_of(v.profile), &textures);
        p.uploaded = Some(key);
    }
    let mesh = (v.shape, v.repeat, !textures.is_empty());
    if v.mesh != Some(mesh) {
        let blob = v
            .shape
            .mesh(v.repeat, mesh.2)
            .encode()
            .expect("the shape bakes");
        p.renderer.upload_mesh(ModelId::from_path(SHAPE), blob);
        v.mesh = Some(mesh);
    }

    // As a scene draws it: its liquid, its water, its outline, its variants.
    let mut scene = Scene::new("material");
    let mut shape = Entity::new("shape");
    shape.model = Some(ModelComponent {
        path: SHAPE.into(),
        material: Some(logical.to_string()),
        ..Default::default()
    });
    scene.entities.push(shape);
    let items = trino_scene::resolve_for(&scene, &app.lib, 0.0, target_of(v.profile)).items;

    p.clear = match v.scene_light {
        true => Color::rgb(env.clear[0], env.clear[1], env.clear[2]),
        false => Color::rgb(58, 60, 66),
    };
    if v.surface.view == trino_core::DebugView::Density {
        let platform = trino_asset_pipeline::Platform::of(target_of(v.profile));
        let (assets, generation) = (app.project.assets_dir(), app.project.generation);
        v.surface.density = app.texel.target(&assets, generation, platform);
    }
    v.surface.ask(&mut p.renderer, Space::WORLD);
    let (beside, scale, lit) = (v.shape.beside(), v.scale, v.scene_light);
    let floor = v.shape != Shape::Plane;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let (at, proj) = p.show(&mut child, rect, floor, |r, _| {
        r.set_water(time, &[]);
        let light = if lit {
            env.core_light()
        } else {
            trino_core::DEFAULT_LIGHT
        };
        // (Its fog is for what is far.)
        r.set_light(&Light {
            fog: trino_core::Fog::NONE,
            ..light
        });
        if lit {
            r.set_linear_light(env.core_linear_light().as_ref());
            r.set_linear_blend(env.core_linear_blend().as_ref());
            r.set_ambient_occlusion(env.core_ao().as_ref());
            r.set_shadows(env.core_shadows().as_ref());
            r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
            r.set_post(env.core_post().as_ref());
        }
        for item in &items {
            if let Some((id, _)) = &item.model {
                let access = trino_core::scene::NodeAccess::NONE;
                let params = ModelParams {
                    shadow: ShadowCast::Auto { blob_radius: 0.0 },
                    ..item.params
                };
                item.draw_with(r, *id, &item.matrix, &params, &access);
            }
        }
        if scale {
            let place = Mat34::from_trs(beside, Quat::IDENTITY, Vec3::ONE);
            r.draw_model_matrix(SCALE, &place, Material::VertexLit, &ModelParams::DEFAULT);
        }
    });
    v.drawn = v.drawn.wrapping_add(1);
    if moving {
        ui.ctx().request_repaint();
    }
    if v.surface.view.is_active() {
        let drawn = p.renderer.debug_view();
        let pixel = at
            .hover_pos()
            .and_then(|m| Reading::pixel(m, proj.rect, p.renderer.internal_size()));
        v.reading.read(&p.renderer, pixel, v.drawn, Space::WORLD);
        show_legend(ui, rect.shrink(2.0), v.surface, drawn, &v.reading);
    }
}

fn controls(v: &mut MaterialPreview, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        for s in Shape::ALL {
            let r = ui.selectable_label(v.shape == s, s.label());
            if r.on_hover_text(s.says()).clicked() {
                v.shape = s;
            }
        }
        let offers = v.preview.as_ref().map(|p| &p.renderer);
        surface_button(ui, &mut v.surface, |d| {
            offers.is_none_or(|r| r.offers_view(d))
        });
    });
    ui.horizontal_wrapped(|ui| {
        for (p, name) in [
            (SimProfile::Native, "PC"),
            (SimProfile::N64, "N64"),
            (SimProfile::N3ds, "3DS"),
        ] {
            let r = ui.selectable_label(v.profile == p, format!("{name} look"));
            if r.on_hover_text(format!("As the {name} draws it")).clicked() {
                v.profile = p;
            }
        }
        let (glyph, tip) = match v.window {
            true => (icon::ARROWS_IN_SIMPLE, "Back to the Inspector"),
            false => (icon::ARROWS_OUT_SIMPLE, "In a window of its own"),
        };
        if theme::named_icon_button(ui, glyph, tip).clicked() {
            v.window ^= true;
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (scene, name, tip) in [
            (false, "Neutral light", "A white light from above, on gray"),
            (
                true,
                "Scene light",
                "The open scene's light, shadows and post-processing",
            ),
        ] {
            let r = ui.selectable_label(v.scene_light == scene, name);
            if r.on_hover_text(tip).clicked() {
                v.scene_light = scene;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        let tip = "A figure of 1.8 m and a rule of two meters, a band to 10 cm";
        ui.checkbox(&mut v.scale, "Figure and rule")
            .on_hover_text(tip);
        let r = egui::ComboBox::from_id_salt("material-repeat")
            .selected_text(format!("Repeat {} m", v.repeat))
            .width(104.0)
            .show_ui(ui, |ui| {
                for m in REPEATS {
                    ui.selectable_value(&mut v.repeat, m, format!("{m} m"));
                }
            })
            .response
            .on_hover_text("How many meters of the surface one repeat of the texture covers");
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Texture repeat")
        });
    });
}

/// The preview in the material's page of the Inspector, or where it went.
pub fn in_inspector(app: &mut App, ui: &mut egui::Ui, logical: &str) {
    if app.material_preview.window {
        app.material_preview.shown = Some(logical.to_string());
        let says = RichText::new("The preview is in its own window").color(c::TEXT_WEAK);
        ui.label(says);
        return;
    }
    let height = (ui.available_width() * 0.8).clamp(160.0, 320.0);
    show(app, ui, logical, height);
}

/// The window, while it is open: the material last selected.
pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(logical) = app.material_preview.shown.clone() else {
        return;
    };
    if !app.material_preview.window {
        return;
    }
    let mut open = true;
    egui::Window::new(format!("{}  Material preview", icon::PALETTE))
        .id(egui::Id::new("material-preview"))
        .open(&mut open)
        .default_size([760.0, 600.0])
        .min_size([320.0, 300.0])
        .show(ctx, |ui| {
            ui.label(RichText::new(&logical).monospace().color(c::TEXT_WEAK));
            let rest: Rect = ui.available_rect_before_wrap();
            // (What the controls over it take.)
            let height = (rest.height() - 120.0).max(140.0);
            show(app, ui, &logical, height);
        });
    app.material_preview.window &= open;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scene with another LUT has it sent before the preview draws by its light.
    #[test]
    fn another_lut_or_texture_is_uploaded() {
        let bricks = ["sprites/bricks".to_string()];
        let key = upload_key(&bricks, Some("luts/dusk"));
        assert_eq!(key, upload_key(&bricks, Some("luts/dusk")));
        assert_ne!(key, upload_key(&bricks, Some("luts/noon")));
        assert_ne!(key, upload_key(&bricks, None));
        assert_ne!(key, upload_key(&[], Some("luts/dusk")));
    }

    fn bounds(mesh: &MeshData) -> ([f32; 3], [f32; 3]) {
        let mut b = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &mesh.positions {
            for k in 0..3 {
                b.0[k] = b.0[k].min(p[k]);
                b.1[k] = b.1[k].max(p[k]);
            }
        }
        b
    }

    #[test]
    fn the_figure_is_as_tall_as_it_says_and_the_rule_two_meters() {
        let all = scale_mesh();
        let (lo, hi) = bounds(&all);
        assert!(
            lo[1].abs() < 1e-5 && (hi[1] - RULE).abs() < 1e-5,
            "{lo:?} {hi:?}"
        );
        // (The rule stands to the left of the figure.)
        let mut figure = all.clone();
        figure.positions.retain(|p| p[0] > -0.4);
        let (lo, hi) = bounds(&figure);
        assert!(
            lo[1].abs() < 1e-4 && (hi[1] - FIGURE).abs() < 1e-4,
            "{lo:?} {hi:?}"
        );
        assert!(all.encode().is_ok());
    }

    /// Every face looks the way its normals do, and a meter of the surface is
    /// a repeat of the texture, or what was asked for.
    #[test]
    fn the_shapes_face_outwards_and_are_unwrapped_in_meters() {
        for shape in Shape::ALL {
            for repeat in [1.0, 0.5] {
                let m = shape.mesh(repeat, true);
                assert!(m.encode().is_ok(), "{shape:?}");
                let at = |i: u32| vec3(m.positions[i as usize]);
                let uv = |i: u32| m.uvs[i as usize];
                let (mut surface, mut texture) = (0.0, 0.0);
                for t in m.indices.as_chunks::<3>().0 {
                    let (a, b, c) = (at(t[0]), at(t[1]), at(t[2]));
                    let n = (b - a).cross(c - a);
                    for i in t {
                        let own = vec3(m.normals[*i as usize]);
                        assert!(n.dot(own) > 0.0, "{shape:?} {t:?}: {n:?} {own:?}");
                    }
                    let (o, p, q) = (uv(t[0]), uv(t[1]), uv(t[2]));
                    let (p, q) = ([p[0] - o[0], p[1] - o[1]], [q[0] - o[0], q[1] - o[1]]);
                    surface += n.dot(n).sqrt() * 0.5;
                    texture += (p[0] * q[1] - p[1] * q[0]).abs() * 0.5;
                }
                // (A ball can't be unwrapped flat: its poles are as wide as
                // its middle there, and half of their cells have no face.)
                let squeezed = match shape {
                    Shape::Sphere => PI / 2.0 * (23.0 / 24.0),
                    _ => 1.0,
                };
                let meters = texture * repeat * repeat / squeezed;
                let off = (meters / surface - 1.0).abs();
                assert!(off < 0.02, "{shape:?}: {meters} of {surface} m2");
            }
        }
    }

    #[test]
    fn the_texture_goes_on_around_the_corner_and_closes_around_the_column() {
        let corner = Shape::Corner.mesh(1.0, true);
        let edge = |n: [f32; 3]| {
            let at = corner
                .positions
                .iter()
                .zip(&corner.normals)
                .position(|(p, m)| *m == n && p[0] == 1.0 && p[1] == 0.0 && p[2] == -1.0);
            corner.uvs[at.expect("a vertex on the edge")]
        };
        assert_eq!(edge([0.0, 0.0, -1.0]), edge([1.0, 0.0, 0.0]));
        let column = Shape::Cylinder.mesh(1.0, true);
        let around = column.uvs[32][0] - column.uvs[0][0];
        assert_eq!(around, 2.0);
    }
}
