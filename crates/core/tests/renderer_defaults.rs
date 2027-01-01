//! The `Renderer` trait's provided methods, through a backend that only
//! implements the five required ones (what a new port starts with): every
//! default must be a documented, harmless no-op, and `draw_model_matrix`
//! must decompose into `draw_model` faithfully.

mod common;

use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Light};
use trino_core::{
    BillboardParams, Caps, Color, FontId, FrameStats, Mat34, Material, ModelId, ModelParams, Rect,
    Renderer, Screen, SpriteId, SpriteParams, TextParams, Transform3, Vec2, Vec3,
};

/// The smallest possible backend: records what reaches it.
#[derive(Default)]
struct Minimal {
    frames: u32,
    sprites: Vec<(SpriteId, Vec2)>,
    models: Vec<(ModelId, Transform3, Material)>,
}

impl Renderer for Minimal {
    fn caps(&self) -> &Caps {
        &Caps::N3DS
    }
    fn begin_frame(&mut self, _clear: Color) {}
    fn draw_sprite(&mut self, sprite: SpriteId, pos: Vec2, _: &SpriteParams) {
        self.sprites.push((sprite, pos));
    }
    fn draw_model(&mut self, m: ModelId, t: &Transform3, mat: Material, _: &ModelParams) {
        self.models.push((m, *t, mat));
    }
    fn end_frame(&mut self) {
        self.frames += 1;
    }
}

fn close(a: Vec3, b: Vec3, eps: f32) -> bool {
    (a.x - b.x).abs() < eps && (a.y - b.y).abs() < eps && (a.z - b.z).abs() < eps
}

#[test]
fn provided_renderer_methods_are_harmless_defaults() {
    let mut r = Minimal::default();
    let dyn_r: &mut dyn Renderer = &mut r;
    assert_eq!(dyn_r.caps(), &Caps::N3DS);
    dyn_r.begin_frame(Color::BLACK);
    dyn_r.set_camera(&Camera3::default());
    dyn_r.set_light(&Light {
        ambient: 1.0,
        ..DEFAULT_LIGHT
    });
    dyn_r.set_local_lights(&[trino_core::LocalLight::point(Vec3::ZERO, Color::WHITE, 2.0)]);
    dyn_r.set_wetness(0.5);
    // A backend that keeps no mesh to show: every model query is `None`.
    let (id, m) = (ModelId(1), Mat34::IDENTITY);
    assert!(!dyn_r.inspect_model(id, &mut |_| panic!("no mesh")));
    assert!(dyn_r.joint_world(id, 0, None, &m).is_none());
    assert!(dyn_r.marker_world(id, "hand", None, &m).is_none());
    assert!(dyn_r.joint_bounds(id, 0).is_none());
    // Nor poses given as matrices, nor springs.
    assert!(dyn_r.push_joint_pose(id, &[m], None).is_none());
    let mut springs = trino_core::anim::Springs::<4>::new();
    assert_eq!(
        dyn_r.pose_springs(id, None, &m, &mut springs, 1.0 / 60.0),
        None
    );
    // A target without surface layers hands out none: the draw is the base.
    let layers = trino_core::SurfaceLayers::new(trino_core::SpriteId(1), 8.0);
    assert_eq!(dyn_r.surface_layers(&layers), trino_core::LayersId::NONE);
    // Nor liquids: the draw is in the mean color.
    let liquid = trino_core::Liquid::DEFAULT;
    assert_eq!(dyn_r.liquid(&liquid), trino_core::LayersId::NONE);
    // Nor toon surfaces: the draw stays plain.
    let toon = trino_core::ToonSurface::with_ramp(trino_core::Ramp::DEFAULT);
    assert_eq!(dyn_r.toon(&toon), trino_core::LayersId::NONE);
    dyn_r.set_ambient_occlusion(Some(&trino_core::AmbientOcclusion::DEFAULT));
    dyn_r.set_ambient_occlusion(None);
    dyn_r.set_post(Some(&trino_core::PostSettings::FILMIC));
    dyn_r.set_post(None);
    dyn_r.set_speed_blur(Some(&trino_core::SpeedBlur::new(0.5)));
    dyn_r.set_speed_blur(None);
    // The atmosphere (ADR 0048): the consoles ignore it by default.
    dyn_r.set_atmosphere(Some(&trino_core::Atmosphere {
        shafts: 0.5,
        ..trino_core::Atmosphere::DUSK
    }));
    dyn_r.set_atmosphere(None);
    // The cutoff and the back faces (ADR 0085): `Caps::draw_modes` says who
    // reads them.
    assert!(!dyn_r.caps().draw_modes);
    dyn_r.set_alpha_cutoff(Some(0.25));
    dyn_r.set_alpha_cutoff(None);
    dyn_r.set_back_faces(true);
    dyn_r.set_back_faces(false);
    // A painted instance's mask (ADR 0128): a target without masks draws the
    // model as it is.
    dyn_r.set_draw_mask(Some(1));
    dyn_r.set_draw_mask(None);
    // The level a draw is, for the `lod` view (ADR 0119).
    dyn_r.set_draw_lod(trino_core::LodTag::impostor(1));
    dyn_r.set_draw_lod(trino_core::LodTag::BASE);
    // Textures written at run time (ADR 0086): refused, with the reason.
    let canvas = SpriteId::from_path("runtime/canvas");
    let image = trino_core::TextureImage {
        width: 1,
        height: 1,
        rgba: &[255; 4],
    };
    let refused = Err(trino_core::TextureRefused::Unsupported);
    assert_eq!(dyn_r.write_texture(canvas, &image, 1), refused);
    assert_eq!(dyn_r.texture_version(canvas), None);
    assert!(!dyn_r.destroy_texture(canvas));
    dyn_r.set_shadows(Some(&trino_core::ShadowSettings::DEFAULT));
    dyn_r.set_shadow_receivers(&[trino_core::ShadowPlane::ground(0.0)]);
    dyn_r.set_shadows(None);
    dyn_r.set_water(
        1.5,
        &[trino_core::Ripple {
            pos: trino_core::Vec2::new(0.0, 0.0),
            age: 0.1,
            strength: 0.1,
        }],
    );
    dyn_r.set_wind(1.5, Some(&trino_core::wind::Wind::BREEZE));
    dyn_r.set_sway(1.0);
    dyn_r.set_wind(0.0, None);
    // A backend that cannot tell draws everything.
    assert!(dyn_r.box_in_view(Vec3::ZERO, Vec3::ZERO));
    dyn_r.draw_billboard(SpriteId(1), Vec3::ZERO, &BillboardParams::DEFAULT);
    // Dynamic meshes: the consoles' tier (none drawn) is the default.
    let quad = [trino_core::DynVertex::new(Vec3::ZERO, Vec3::new(0.0, 1.0, 0.0), Color::WHITE); 3];
    dyn_r.draw_mesh(
        &trino_core::DynamicMesh::new(&quad, &[0, 1, 2]),
        &Mat34::IDENTITY,
        &ModelParams::DEFAULT,
    );
    // Render targets (#184): the consoles' answer (none) is the default,
    // and ending none is harmless.
    let mirror = trino_core::RenderTarget::new("targets/mirror", 64, 32);
    assert!(!dyn_r.begin_target(&mirror, Color::BLACK));
    dyn_r.end_target();
    dyn_r.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
    dyn_r.draw_text(FontId(3), Vec2::ZERO, "hello", &TextParams::DEFAULT);
    assert_eq!(dyn_r.measure_text(FontId(3), "hello", 2.0), Vec2::ZERO);
    // Glyph text, scissor and 2D triangles (#196): a backend that has none
    // hands out no glyphs, draws the plain text, clips and draws nothing.
    dyn_r.text_glyphs(
        FontId(3),
        Vec2::ZERO,
        "hello",
        &TextParams::DEFAULT,
        &mut |_| panic!("no glyph table"),
    );
    dyn_r.draw_text_fx(
        FontId(3),
        Vec2::ZERO,
        "hello",
        &TextParams::DEFAULT,
        &trino_core::TextFx::DEFAULT,
        &mut |_| panic!("no glyph is posed"),
    );
    dyn_r.set_scissor(Some(Rect::new(0.0, 0.0, 4.0, 4.0)));
    assert_eq!(dyn_r.scissor(), None);
    dyn_r.set_scissor(None);
    let corner = trino_core::Vertex2d::new(Vec2::ZERO, Color::WHITE);
    dyn_r.draw_triangles_2d(None, &[corner; 3]);
    dyn_r.draw_triangles_2d(Some(SpriteId(1)), &[corner; 3]);
    assert_eq!(dyn_r.second_screen(), None);
    dyn_r.set_screen(1);
    dyn_r.end_frame();
    assert_eq!(dyn_r.stats(), FrameStats::default());
    assert_eq!(dyn_r.read_pixel(0, 0), None);
    // No quality preset biases LODs unless the backend applies one (#55).
    assert_eq!(dyn_r.lod_bias(), 1.0);
    // Nothing compiles at run time by default (the N64 and the 3DS, #101).
    let warm = dyn_r.precompile(&trino_core::PrecompileRequest::EVERYTHING);
    assert_eq!(warm, trino_core::PrecompileStatus::DONE);
    assert!(dyn_r.precompile_status().is_done());
    // The caps' safe area (none on the 3DS) and no UI budget check (#58).
    assert_eq!(dyn_r.safe_area(Screen::Top), trino_core::Insets::ZERO);
    assert_eq!(dyn_r.safe_area(Screen::Bottom), trino_core::Insets::ZERO);
    dyn_r.ui_stats(trino_core::UiStats {
        nodes: u16::MAX,
        draws: u16::MAX,
        ..Default::default()
    });
    // Stereo (#63): a no-op without a stereo backend; always mono, no
    // right eye to read.
    dyn_r.set_stereo(Some(
        &trino_core::StereoSettings::new(0.1, 4.0).with_slider(1.0),
    ));
    dyn_r.set_layer_depth(trino_core::LayerDepth(8));
    assert_eq!(dyn_r.stereo_eye(), trino_core::Eye::Mono);
    assert_eq!(dyn_r.read_eye_pixel(trino_core::Eye::Right, 0, 0), None);
    assert_eq!(dyn_r.read_eye_pixel(trino_core::Eye::Left, 0, 0), None);
    assert_eq!(dyn_r.stats().stereo, trino_core::StereoStats::default());
    // None of the defaults draws through the required methods.
    assert!(r.sprites.is_empty() && r.models.is_empty());
    assert_eq!(r.frames, 1);
}

/// The typed screen API over a single-screen backend: everything
/// collapses onto the top screen, and asking for the bottom says no.
#[test]
fn screen_api_collapses_on_a_single_screen() {
    let mut r = Minimal::default();
    let dyn_r: &mut dyn Renderer = &mut r;
    dyn_r.begin_frame(Color::BLACK);
    assert_eq!(dyn_r.screen(), Screen::Top);
    assert_eq!(
        dyn_r.screen_size(Screen::Top),
        Some(Vec2::new(400.0, 240.0)),
        "the top is the caps' picture"
    );
    assert_eq!(dyn_r.screen_size(Screen::Bottom), None);
    assert!(!dyn_r.on_screen(Screen::Bottom), "no bottom screen here");
    assert_eq!(dyn_r.screen(), Screen::Top, "draws stay on the top");
    assert!(dyn_r.on_screen(Screen::Top));
    assert_eq!(dyn_r.read_screen_pixel(Screen::Top, 0, 0), None);
    assert_eq!(dyn_r.read_screen_pixel(Screen::Bottom, 0, 0), None);
    dyn_r.end_frame();
}

/// The provided `on_screen` over a two-screen backend: top first, then
/// the bottom; going back to the top is refused (and reported).
#[test]
fn screen_api_goes_top_then_bottom() {
    let mut r = common::Recorder::default();
    let dyn_r: &mut dyn Renderer = &mut r;
    dyn_r.begin_frame(Color::BLACK);
    assert_eq!(
        dyn_r.screen_size(Screen::Bottom),
        Some(Vec2::new(320.0, 240.0))
    );
    assert!(dyn_r.on_screen(Screen::Top));
    assert!(dyn_r.on_screen(Screen::Bottom));
    assert_eq!(dyn_r.screen(), Screen::Bottom);
    assert!(!dyn_r.on_screen(Screen::Top), "no way back this frame");
    assert_eq!(dyn_r.screen(), Screen::Bottom);
    dyn_r.end_frame();
    dyn_r.begin_frame(Color::BLACK);
    assert_eq!(dyn_r.screen(), Screen::Top, "every frame starts on top");
    dyn_r.end_frame();
}

#[test]
fn draw_model_matrix_default_decomposes_into_draw_model() {
    let mut r = Minimal::default();
    let t = Transform3 {
        position: Vec3::new(1.5, -2.0, 7.25),
        rotation: Vec3::new(0.3, -0.7, 1.1),
        scale: Vec3::new(2.0, 0.5, 3.0),
    };
    r.draw_model_matrix(
        ModelId(9),
        &t.matrix(),
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    assert_eq!(r.models.len(), 1);
    let (id, got, mat) = r.models[0];
    assert_eq!(id, ModelId(9));
    assert_eq!(mat, Material::VertexLit);
    assert!(close(got.position, t.position, 1e-6), "{got:?}");
    // sin/cos are ~1e-4 approximations, so the basis is unit to ~1e-3.
    assert!(close(got.scale, t.scale, 5e-3), "{got:?}");
    // The core's trig is an approximation (~1e-4 sin/cos, ~5e-3 atan2).
    assert!(close(got.rotation, t.rotation, 1e-2), "{got:?}");
    // Rebuilding the matrix from the decomposition lands every corner of
    // a unit box within a hair of the original.
    for corner in [
        Vec3::ONE,
        Vec3::new(-1.0, 1.0, -1.0),
        Vec3::new(0.5, -1.0, 0.25),
    ] {
        let a = t.matrix().transform_point(corner);
        let b = got.matrix().transform_point(corner);
        assert!(close(a, b, 0.05), "{a:?} vs {b:?}");
    }

    // The identity matrix is the default transform.
    r.draw_model_matrix(
        ModelId(1),
        &Mat34::IDENTITY,
        Material::Sprite,
        &ModelParams::DEFAULT,
    );
    let (_, ident, _) = r.models[1];
    assert!(close(ident.position, Vec3::ZERO, 1e-6));
    // The software sqrt is a 2-step Newton estimate.
    assert!(close(ident.scale, Vec3::ONE, 1e-4));
    assert!(close(ident.rotation, Vec3::ZERO, 1e-6));
}

#[test]
fn param_defaults_and_constructors() {
    assert_eq!(SpriteParams::default(), SpriteParams::DEFAULT);
    assert_eq!(SpriteParams::DEFAULT.scale, Vec2::ONE);
    assert_eq!(SpriteParams::DEFAULT.region, None);
    assert_eq!(SpriteParams::DEFAULT.filter, trino_core::TexFilter::Default);
    // The filter sits in the padding: a recorded sprite costs what it did.
    assert_eq!(size_of::<SpriteParams>(), 40);
    assert_eq!(TextParams::default(), TextParams::DEFAULT);
    assert_eq!(TextParams::tinted(Color::BLACK).tint, Color::BLACK);
    assert_eq!(TextParams::tinted(Color::BLACK).scale, 1.0);
    assert_eq!(BillboardParams::default(), BillboardParams::DEFAULT);
    assert_eq!(ModelParams::default(), ModelParams::DEFAULT);
    let red = ModelParams::tinted(Color::rgb(255, 0, 0));
    assert_eq!(red.tint, Color::rgb(255, 0, 0));
    assert_eq!(red.emissive, Color::BLACK);
    assert_eq!(Material::default(), Material::Sprite);
    assert_eq!(Transform3::default().matrix(), Mat34::IDENTITY);
    // Handles hash the logical path the same way the bake does.
    assert_eq!(
        SpriteId::from_path("sprites/hero").0,
        trino_core::asset_id("sprites/hero")
    );
    assert_eq!(
        ModelId::from_path("models/a"),
        ModelId::from_path("models/a")
    );
    assert_ne!(
        ModelId::from_path("models/a"),
        ModelId::from_path("models/b")
    );
    assert_eq!(
        FontId::from_path("fonts/ui").0,
        trino_core::asset_id("fonts/ui")
    );
}

/// The recording test double (shared by the other suites) reports what it
/// counted through `stats()` once the frame ends, like real backends.
#[test]
fn recorder_stats_cover_the_last_finished_frame() {
    let mut r = common::Recorder::new();
    r.add_mesh(ModelId(1), common::bounded_cube());
    r.begin_frame(Color::BLACK);
    r.draw_sprite(SpriteId(2), Vec2::ZERO, &SpriteParams::DEFAULT);
    r.fill_rect(Rect::new(1.0, 1.0, 2.0, 2.0), Color::WHITE);
    r.draw_model(
        ModelId(1),
        &Transform3::default(),
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    assert_eq!(r.stats(), FrameStats::default(), "not finished yet");
    r.end_frame();
    let s = r.stats();
    assert_eq!(s.sprites, 2);
    assert_eq!(s.models, 1);
    // A cube seen face-on: one face (two triangles) toward the camera.
    assert_eq!(s.tris, 2);
    assert_eq!(s.tnl.emitted, 2);
    assert_eq!(s.tnl.tris_in, 12);
}
