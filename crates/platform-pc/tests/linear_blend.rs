//! Blending in linear light on the PC renderer (issue #238, ADR 0068): a
//! warm color at 9% over a dark blue, against numbers worked out by hand,
//! for each kind of translucent draw, on the screen and in a render target,
//! whatever the frame goes through (MSAA, a render scale, the post stack,
//! both T&L paths, the sRGB view and the copies WebGL2 takes). Then what
//! linear blending leaves alone, and that a frame without it is byte for
//! byte the old one and builds nothing.

mod common;

use std::path::PathBuf;

use common::{assert_near, headless, px, write_png};
use trino_core::lit::{self, Ambient, LinearBlend, LinearLight, Reflection};
use trino_core::text::atlas_of;
use trino_core::{
    AmbientOcclusion, Atmosphere, BillboardParams, Blend, Bloom, Camera3, Color, DynRes, DynVertex,
    DynamicMesh, Fog, GlyphPose, Light, Mat34, Material, ModelId, ModelParams, PostSettings,
    QualitySettings, Rect, RenderTarget, Renderer, Shading, ShadowCast, ShadowPlane,
    ShadowSettings, ShadowTier, SpeedBlur, SpriteId, SpriteParams, TexFilter, TextFx, TextOutline,
    TextParams, Tonemap, Vec2, Vec3, Vertex2d, Water,
};
use trino_platform_pc::{AoView, PcRenderer, SimProfile};

const W: u32 = 480;
const H: u32 = 270;

// --- the sum, by hand -------------------------------------------------------
//
// The background (22, 22, 46) is 0.00802, 0.00802, 0.02732 in linear light
// (sRGB: ((c/255 + 0.055)/1.055)^2.4). The source (255, 210, 63) is 1,
// 0.64448, 0.04971, and its alpha 23/255 = 0.0902. Over:
//   0.0902·1       + 0.9098·0.00802 = 0.09749 → 88
//   0.0902·0.64448 + 0.9098·0.00802 = 0.06543 → 72
//   0.0902·0.04971 + 0.9098·0.02732 = 0.02934 → 48
// and added: 0.09821, 0.06615, 0.03180 → 88, 73, 50.
// On the encoded values: 43, 39, 48 and 45, 41, 52.

const BG: Color = Color::rgb(22, 22, 46);
const WARM: Color = Color::rgba(255, 210, 63, 23);
const OVER: [u8; 3] = [88, 72, 48];
const OVER_ENCODED: [u8; 3] = [43, 39, 48];
const ADDED: [u8; 3] = [88, 73, 50];
const ADDED_ENCODED: [u8; 3] = [45, 41, 52];

/// One GPU test at a time in this binary (see `local_lights.rs`).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

const QUAD: ModelId = ModelId(0x2381);
const TEXTURED: ModelId = ModelId(0x2382);
const BLOCK: ModelId = ModelId(0x2383);
const POND: ModelId = ModelId(0x2384);
/// Every texel the warm color at its alpha.
const WARM_TEX: SpriteId = SpriteId(0x2391);
const PANEL: SpriteId = SpriteId(0x2392);

fn blob(v: &[DynVertex], i: &[u16], uvs: bool) -> Vec<u8> {
    let mesh = DynamicMesh {
        uvs,
        ..DynamicMesh::new(v, i)
    };
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut b).unwrap();
    b
}

/// A unit square facing the camera (−z).
fn quad(c: Color, uvs: bool) -> Vec<u8> {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].map(|(x, y)| DynVertex {
        uv: Vec2::new(x + 0.5, 0.5 - y),
        ..DynVertex::new(Vec3::new(x, y, 0.0), n, c)
    });
    blob(&v, &[0, 2, 1, 0, 3, 2], uvs)
}

/// A flat pond, 8 × 8 cells.
fn pond() -> Vec<u8> {
    let n = Vec3::new(0.0, 1.0, 0.0);
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for z in 0..9u16 {
        for x in 0..9u16 {
            let p = Vec3::new(x as f32 / 8.0 - 0.5, 0.0, z as f32 / 8.0 - 0.5);
            v.push(DynVertex {
                uv: Vec2::new(p.x, p.z),
                ..DynVertex::new(p, n, Color::rgba(60, 120, 160, 140))
            });
            if x < 8 && z < 8 {
                let a = z * 9 + x;
                i.extend([a, a + 9, a + 1, a + 1, a + 9, a + 10]);
            }
        }
    }
    blob(&v, &i, true)
}

struct Fixture {
    r: PcRenderer,
    font: trino_core::FontId,
    atlas: (u32, u32),
}

/// The renderer with its art: the font's atlas is one coverage everywhere,
/// 23/255, so any pixel of a glyph is what an antialiased edge is.
fn fixture(name: &str) -> Option<Fixture> {
    let mut r = headless(SimProfile::Native)?;
    r.set_internal_size(W, H);
    r.set_hw_tnl(true);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-projects/linear-blend")
        .join(name);
    let assets = common::bake_project(&dir);
    common::upload(&assets, &mut r, None);
    let atlas = atlas_of(common::font());
    let s = assets.sprites.iter().find(|s| s.id == atlas.0).unwrap();
    let edge = [255, 255, 255, WARM.a].repeat((s.width * s.height) as usize);
    r.upload_sprite(atlas, s.width, s.height, &edge);
    r.upload_sprite(WARM_TEX, 4, 4, &[WARM.r, WARM.g, WARM.b, WARM.a].repeat(16));
    r.upload_mesh(QUAD, quad(WARM, false));
    r.upload_mesh(TEXTURED, quad(Color::WHITE, true));
    r.upload_mesh(BLOCK, quad(Color::rgb(90, 140, 70), false));
    r.upload_mesh(POND, pond());
    Some(Fixture {
        r,
        font: common::font(),
        atlas: (s.width, s.height),
    })
}

/// 64 pixels a world unit at z = 0, the origin in the middle.
fn camera(h: f32) -> Camera3 {
    let d = 10.0;
    Camera3 {
        eye: Vec3::new(0.0, 0.0, -d),
        target: Vec3::ZERO,
        fov_y: 2.0 * (h / 2.0 / 64.0 / d).atan(),
        ..Camera3::DEFAULT
    }
}

fn at(x: f32, y: f32, z: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(x, y, z))
}

const UNLIT: ModelParams = ModelParams {
    shading: Shading::Unlit,
    ..ModelParams::DEFAULT
};

/// A patch of the test card: what draws it, where to look, whether it is
/// the 3D's, the 2D's or the text's, and whether it adds.
type Patch = (&'static str, (u32, u32), Class, bool);

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Scene,
    Ui,
    Text,
}

const CARD: [Patch; 10] = [
    ("rectangle under the 3D", (30, 30), Class::Ui, false),
    ("translucent model", (112, 135), Class::Scene, false),
    ("textured model", (176, 135), Class::Scene, false),
    ("additive model", (240, 135), Class::Scene, true),
    ("billboard", (304, 135), Class::Scene, false),
    ("additive textured model", (368, 135), Class::Scene, true),
    ("rectangle", (30, 230), Class::Ui, false),
    ("textured quad", (80, 230), Class::Ui, false),
    ("2D triangles", (130, 230), Class::Ui, false),
    ("a glyph's edge", (184, 234), Class::Text, false),
];

/// The card: each patch once, over the clear color.
fn card(r: &mut PcRenderer, font: trino_core::FontId, h: u32) {
    r.set_camera(&camera(h as f32));
    r.fill_rect(Rect::new(10.0, 10.0, 40.0, 40.0), WARM);
    let y = (h as f32 / 2.0 - 135.0) / 64.0;
    let x = |k: f32| k;
    r.draw_model_matrix(QUAD, &at(x(-2.0), y, 0.0), Material::VertexLit, &UNLIT);
    let textured = ModelParams {
        texture: Some(WARM_TEX),
        ..UNLIT
    };
    r.draw_model_matrix(
        TEXTURED,
        &at(x(-1.0), y, 0.0),
        Material::VertexLit,
        &textured,
    );
    let add = |p| ModelParams {
        blend: Blend::Add,
        ..p
    };
    r.draw_model_matrix(QUAD, &at(x(0.0), y, 0.0), Material::VertexLit, &add(UNLIT));
    r.draw_billboard(
        SpriteId(FILL),
        Vec3::new(x(1.0), y, 0.0),
        &BillboardParams {
            size: Vec2::new(0.9, 0.9),
            tint: WARM,
            ..BillboardParams::DEFAULT
        },
    );
    r.draw_model_matrix(
        TEXTURED,
        &at(x(2.0), y, 0.0),
        Material::VertexLit,
        &add(textured),
    );
    r.fill_rect(Rect::new(10.0, 210.0, 40.0, 40.0), WARM);
    r.draw_sprite(
        WARM_TEX,
        Vec2::new(60.0, 210.0),
        &SpriteParams {
            scale: Vec2::new(10.0, 10.0),
            ..SpriteParams::DEFAULT
        },
    );
    let v = |x: f32, y: f32| Vertex2d {
        pos: Vec2::new(x, y),
        uv: Vec2::ZERO,
        color: WARM,
    };
    r.draw_triangles_2d(
        None,
        &[
            v(110.0, 210.0),
            v(150.0, 210.0),
            v(150.0, 250.0),
            v(110.0, 210.0),
            v(150.0, 250.0),
            v(110.0, 250.0),
        ],
    );
    r.draw_text(
        font,
        Vec2::new(170.0, 210.0),
        "A",
        &TextParams {
            scale: 5.0,
            tint: Color::rgb(WARM.r, WARM.g, WARM.b),
            ..TextParams::DEFAULT
        },
    );
}

/// An opaque white 4×4 sprite for the billboard.
const FILL: u32 = 0x2393;

fn frame(f: &mut Fixture, blend: Option<LinearBlend>, draw: impl Fn(&mut PcRenderer)) -> Vec<u8> {
    f.r.begin_frame(BG);
    f.r.set_linear_blend(blend.as_ref());
    draw(&mut f.r);
    f.r.end_frame();
    f.r.read_offscreen()
}

/// `blend`'s answer for every patch of the card. Under the post stack
/// (`post`), `scene` puts all that the 3D's picture holds in linear light:
/// the rectangle under the 3D too, whatever `ui` says.
#[track_caller]
fn check_card(buf: &[u8], w: u32, blend: LinearBlend, post: bool, what: &str) {
    for (name, (x, y), class, adds) in CARD {
        let under = post && blend.scene && name == "rectangle under the 3D";
        let linear = under
            || match class {
                Class::Scene => blend.scene,
                Class::Ui => blend.ui,
                Class::Text => blend.text,
            };
        let want = match (linear, adds) {
            (true, false) => OVER,
            (true, true) => ADDED,
            (false, false) => OVER_ENCODED,
            (false, true) => ADDED_ENCODED,
        };
        assert_near(px(buf, w, x, y), want, 1, &format!("{what}: {name}"));
    }
}

/// How a frame gets to the screen.
#[derive(Clone, Copy, Debug)]
struct Way {
    copies: bool,
    msaa: bool,
    scale: f32,
    sharpen: f32,
    dynres: bool,
    post: bool,
    hw_tnl: bool,
}

const PLAIN: Way = Way {
    copies: false,
    msaa: false,
    scale: 1.0,
    sharpen: 0.0,
    dynres: false,
    post: false,
    hw_tnl: true,
};

fn set_way(r: &mut PcRenderer, w: Way) {
    r.apply_quality(&QualitySettings {
        msaa: if w.msaa { 4 } else { 1 },
        render_scale: w.scale,
        dynamic_resolution: w.dynres.then_some(DynRes {
            min_scale: 0.5,
            max_scale: 1.5,
            ..DynRes::DEFAULT
        }),
        sharpen: w.sharpen,
        ..QualitySettings::default()
    });
    r.set_linear_blend_copies(w.copies);
    r.set_hw_tnl(w.hw_tnl);
}

fn ways() -> Vec<Way> {
    let mut all = Vec::new();
    for copies in [false, true] {
        for hw_tnl in [true, false] {
            for msaa in [false, true] {
                for post in [false, true] {
                    for scale in [1.0, 0.5] {
                        all.push(Way {
                            copies,
                            msaa,
                            scale,
                            post,
                            hw_tnl,
                            ..PLAIN
                        });
                    }
                }
            }
        }
    }
    all.extend([false, true].map(|copies| Way {
        copies,
        msaa: true,
        dynres: true,
        ..PLAIN
    }));
    all
}

/// The scene alone.
const SCENE: LinearBlend = LinearBlend {
    scene: true,
    ..LinearBlend::OFF
};

#[test]
fn every_translucent_draw_gives_the_hand_made_numbers() {
    let _g = gpu();
    let Some(mut f) = fixture("card") else { return };
    f.r.upload_sprite(SpriteId(FILL), 4, 4, &[255; 64]);
    let font = f.font;
    for w in ways() {
        set_way(&mut f.r, w);
        let draw = |r: &mut PcRenderer| {
            if w.post {
                r.set_post(Some(&PostSettings::DEFAULT));
            }
            card(r, font, H);
        };
        for (name, blend) in [
            ("all", LinearBlend::ALL),
            ("scene", SCENE),
            ("off", LinearBlend::OFF),
        ] {
            let buf = frame(&mut f, Some(blend), draw);
            check_card(&buf, W, blend, w.post, &format!("{name}, {w:?}"));
            let t = f.r.frame_times();
            assert_eq!(t.linear_blend_passes > 0, blend.is_on(), "{w:?}");
            // The post stack's scene is linear light and copies nothing,
            // with or without sRGB views (WebGL2): only 2D and text on the
            // 8-bit picture, or a scene that is one, can need a copy.
            let copied = match (w.copies, w.post) {
                (false, _) => false,
                (true, true) => blend.ui || blend.text,
                (true, false) => blend.is_on(),
            };
            assert_eq!(t.linear_blend_copies > 0, copied, "{name}, {w:?}");
            assert_eq!(t.post_passes, u32::from(w.post));
        }
        if !w.copies && !w.post && w.hw_tnl && w.scale == 1.0 && !w.msaa {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/evidence/linear-blend");
            let buf = frame(&mut f, Some(LinearBlend::ALL), draw);
            write_png(&dir.join("card_linear.png"), W, H, &buf);
            let buf = frame(&mut f, None, draw);
            write_png(&dir.join("card_encoded.png"), W, H, &buf);
        }
    }
}

/// Each class is chosen on its own, and a frame may change its mind.
#[test]
fn the_scene_the_2d_and_the_text_are_chosen_apart() {
    let _g = gpu();
    let Some(mut f) = fixture("classes") else {
        return;
    };
    f.r.upload_sprite(SpriteId(FILL), 4, 4, &[255; 64]);
    let font = f.font;
    for bits in 0..8 {
        let blend = LinearBlend {
            scene: bits & 1 != 0,
            ui: bits & 2 != 0,
            text: bits & 4 != 0,
        };
        for (copies, post) in [(false, false), (true, false), (false, true), (true, true)] {
            f.r.set_linear_blend_copies(copies);
            let buf = frame(&mut f, Some(blend), |r| {
                r.set_post(post.then_some(&PostSettings::DEFAULT));
                card(r, font, H);
            });
            let what = format!("{blend:?}, copies {copies}, post {post}");
            check_card(&buf, W, blend, post, &what);
        }
    }
    f.r.set_linear_blend_copies(false);
    // Turned on and off between draws: a model drawn before the change
    // keeps the blend it was drawn under.
    let mixed = |r: &mut PcRenderer| {
        r.set_camera(&camera(H as f32));
        r.draw_model_matrix(QUAD, &at(-2.0, 0.0, 0.0), Material::VertexLit, &UNLIT);
        r.set_linear_blend(Some(&LinearBlend::ALL));
        r.draw_model_matrix(QUAD, &at(0.0, 0.0, 0.0), Material::VertexLit, &UNLIT);
        r.set_linear_blend(None);
        r.draw_model_matrix(QUAD, &at(2.0, 0.0, 0.0), Material::VertexLit, &UNLIT);
        r.fill_rect(Rect::new(10.0, 10.0, 20.0, 20.0), WARM);
        r.set_linear_blend(Some(&LinearBlend::ALL));
        r.set_scissor(Some(Rect::new(40.0, 10.0, 10.0, 20.0)));
        r.fill_rect(Rect::new(40.0, 10.0, 20.0, 20.0), WARM);
    };
    let buf = frame(&mut f, None, mixed);
    let bg = [BG.r, BG.g, BG.b];
    for (what, p, want) in [
        ("before", (112, 135), OVER_ENCODED),
        ("on", (240, 135), OVER),
        ("after", (368, 135), OVER_ENCODED),
        ("encoded rectangle", (20, 20), OVER_ENCODED),
        ("linear rectangle", (45, 20), OVER),
        ("past its scissor", (55, 20), bg),
    ] {
        assert_near(px(&buf, W, p.0, p.1), want, 1, what);
    }
    // Under the post stack a scene has one space, so asking for `scene`
    // anywhere in the frame is asking for the whole of it. The 2D after the
    // last 3D draw still changes its mind.
    let buf = frame(&mut f, None, |r| {
        r.set_post(Some(&PostSettings::DEFAULT));
        mixed(r);
    });
    assert_eq!(f.r.frame_times().linear_blend_copies, 0);
    for (what, p, want) in [
        ("before", (112, 135), OVER),
        ("on", (240, 135), OVER),
        ("after", (368, 135), OVER),
        ("encoded rectangle", (20, 20), OVER_ENCODED),
        ("linear rectangle", (45, 20), OVER),
    ] {
        assert_near(px(&buf, W, p.0, p.1), want, 1, &format!("post: {what}"));
    }
}

/// In a camera's texture, on both routes, and shown on the screen.
#[test]
fn a_render_target_blends_as_the_screen_does() {
    let _g = gpu();
    let Some(mut f) = fixture("target") else {
        return;
    };
    f.r.upload_sprite(SpriteId(FILL), 4, 4, &[255; 64]);
    let font = f.font;
    let target = RenderTarget::new("targets/linear-blend", 416, 270);
    for w in ways() {
        set_way(&mut f.r, w);
        for blend in [LinearBlend::ALL, LinearBlend::OFF] {
            f.r.begin_frame(Color::BLACK);
            if w.post {
                f.r.set_post(Some(&PostSettings::DEFAULT));
            }
            f.r.set_linear_blend(Some(&blend));
            assert!(f.r.begin_target(&target, BG));
            f.r.set_camera(&camera(270.0));
            // The card is laid out for the screen's width.
            let shift = (W as f32 - 416.0) / 2.0;
            f.r.fill_rect(Rect::new(10.0, 10.0, 40.0, 40.0), WARM);
            f.r.draw_model_matrix(QUAD, &at(-2.0, 0.0, 0.0), Material::VertexLit, &UNLIT);
            let add = ModelParams {
                blend: Blend::Add,
                ..UNLIT
            };
            f.r.draw_model_matrix(QUAD, &at(0.0, 0.0, 0.0), Material::VertexLit, &add);
            f.r.draw_text(
                font,
                Vec2::new(170.0, 210.0),
                "A",
                &TextParams {
                    scale: 5.0,
                    tint: Color::rgb(WARM.r, WARM.g, WARM.b),
                    ..TextParams::DEFAULT
                },
            );
            f.r.end_target();
            f.r.draw_sprite(target.sprite, Vec2::ZERO, &SpriteParams::DEFAULT);
            f.r.end_frame();
            let (over, added) = if blend.is_on() {
                (OVER, ADDED)
            } else {
                (OVER_ENCODED, ADDED_ENCODED)
            };
            let own = f.r.read_target(&target).unwrap();
            let screen = f.r.read_offscreen();
            for (name, buf, bw) in [("target", &own, 416), ("screen", &screen, W)] {
                let what = |p: &str| format!("{name}: {p}, {blend:?}, {w:?}");
                let x = |s: f32| (s - shift) as u32;
                assert_near(px(buf, bw, 30, 30), over, 1, &what("rectangle"));
                assert_near(px(buf, bw, x(112.0), 135), over, 1, &what("model"));
                assert_near(px(buf, bw, x(240.0), 135), added, 1, &what("additive"));
                assert_near(px(buf, bw, 184, 234), over, 1, &what("glyph"));
            }
        }
    }
}

/// The definition of the premultiplied form: linear light times alpha. A
/// black draw at the alpha (it takes `dst·(1 − a)`) and the color added at
/// the same alpha are one straight draw.
#[test]
fn a_premultiplied_draw_is_a_black_one_and_an_additive_one() {
    let _g = gpu();
    let Some(mut f) = fixture("premultiplied") else {
        return;
    };
    let black = ModelParams {
        tint: Color::rgb(0, 0, 0),
        ..UNLIT
    };
    let add = ModelParams {
        blend: Blend::Add,
        ..UNLIT
    };
    for copies in [false, true] {
        f.r.set_linear_blend_copies(copies);
        let buf = frame(&mut f, Some(LinearBlend::ALL), |r| {
            r.set_camera(&camera(H as f32));
            r.draw_model_matrix(QUAD, &at(-1.0, 0.0, 0.0), Material::VertexLit, &UNLIT);
            r.draw_model_matrix(QUAD, &at(1.0, 0.0, 0.1), Material::VertexLit, &black);
            r.draw_model_matrix(QUAD, &at(1.0, 0.0, 0.0), Material::VertexLit, &add);
        });
        assert_near(px(&buf, W, 176, 135), OVER, 1, "straight");
        assert_near(px(&buf, W, 304, 135), OVER, 1, "black, then added");
    }
    let a = WARM.a as f32 / 255.0;
    let p = lit::over_premultiplied(BG, lit::linear(WARM) * a, a);
    assert_eq!([p.r, p.g, p.b], OVER);
}

/// Light adds past white in the post stack's scene, and an exposure brings
/// it back: 0.5 twice is 1, and half of 2.0 is 1 as well.
#[test]
fn light_adds_past_white_under_the_post_stack() {
    let _g = gpu();
    let Some(mut f) = fixture("past-white") else {
        return;
    };
    f.r.upload_mesh(QUAD, quad(Color::WHITE, false));
    let add = ModelParams {
        blend: Blend::Add,
        ..UNLIT
    };
    // White (1.0) four times is 4; an exposure of 1/8 leaves 0.5: 188.
    let buf = frame(&mut f, Some(LinearBlend::ALL), |r| {
        r.set_post(Some(&PostSettings {
            exposure: 0.125,
            ..PostSettings::DEFAULT
        }));
        r.set_camera(&camera(H as f32));
        for k in 0..4 {
            r.draw_model_matrix(
                QUAD,
                &at(0.0, 0.0, k as f32 * 0.01),
                Material::VertexLit,
                &add,
            );
        }
    });
    let bg = lit::linear(BG);
    let want = lit::display((bg + Vec3::new(4.0, 4.0, 4.0)) * 0.125);
    assert_near(px(&buf, W, 240, 135), [want.r, want.g, want.b], 1, "sum");
}

/// Outlined translucent text blends as one, in linear light too.
#[test]
fn a_fading_outlined_text_blends_once() {
    let _g = gpu();
    let Some(mut f) = fixture("outline") else {
        return;
    };
    let atlas = atlas_of(common::font());
    let (w, h) = f.atlas;
    f.r.upload_sprite(atlas, w, h, &[255].repeat((w * h * 4) as usize));
    let font = f.font;
    let fx = TextFx {
        outline: Some(TextOutline {
            width: 2.0,
            color: Color::rgb(WARM.r, WARM.g, WARM.b),
        }),
        ..TextFx::default()
    };
    for (blend, want) in [
        (LinearBlend::ALL, OVER),
        (LinearBlend::OFF, OVER_ENCODED),
        (
            LinearBlend {
                text: false,
                ..LinearBlend::ALL
            },
            OVER_ENCODED,
        ),
    ] {
        for copies in [false, true] {
            f.r.set_linear_blend_copies(copies);
            let buf = frame(&mut f, Some(blend), |r| {
                // A rectangle first: the text changes the space or not.
                r.fill_rect(Rect::new(10.0, 10.0, 20.0, 20.0), WARM);
                let p = TextParams {
                    scale: 5.0,
                    tint: WARM,
                    ..TextParams::DEFAULT
                };
                r.draw_text_fx(font, Vec2::new(170.0, 210.0), "A", &p, &fx, &mut |_| {
                    GlyphPose::default()
                });
            });
            assert_near(px(&buf, W, 184, 234), want, 1, &format!("{blend:?}"));
        }
    }
}

/// Opaque work is the same picture, and without the post stack so are its
/// multisampled edges: the resolve averages encoded values with and without
/// linear blending. The post stack's linear scene averages light
/// (`msaa_edges_average_light_in_a_linear_scene`): there only the insides
/// are held. And the depth outlives the passes: what is behind stays hidden.
#[test]
fn opaque_pixels_edges_and_depth_do_not_move() {
    let _g = gpu();
    let Some(mut f) = fixture("opaque") else {
        return;
    };
    let turned = |x: f32, z: f32| {
        Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, 0.0, 0.3),
            Vec3::new(1.4, 1.4, 1.4),
            Vec3::new(x, 0.0, z),
        )
    };
    for w in ways() {
        set_way(&mut f.r, w);
        let draw = |blended: bool| {
            move |r: &mut PcRenderer| {
                if w.post {
                    r.set_post(Some(&PostSettings::DEFAULT));
                }
                r.set_camera(&camera(H as f32));
                r.draw_model_matrix(BLOCK, &turned(-1.5, 0.0), Material::VertexLit, &UNLIT);
                r.draw_model_matrix(BLOCK, &turned(1.5, 0.0), Material::VertexLit, &UNLIT);
                if blended {
                    // Wholly hidden by the first block, and one far off.
                    r.draw_model_matrix(QUAD, &at(-1.5, 0.0, 1.0), Material::VertexLit, &UNLIT);
                    r.draw_model_matrix(QUAD, &at(0.0, 1.5, 0.0), Material::VertexLit, &UNLIT);
                    // Then opaque again, in the same pass or the next.
                    r.fill_rect(Rect::new(0.0, 0.0, 4.0, 4.0), WARM);
                }
                r.draw_model_matrix(BLOCK, &turned(0.0, 0.5), Material::VertexLit, &UNLIT);
            }
        };
        let plain = frame(&mut f, None, draw(false));
        let linear = frame(&mut f, Some(LinearBlend::ALL), draw(true));
        // Averaged neighbors: a multisampled edge, or a scaled picture's.
        let averaged = w.post && (w.msaa || w.scale != 1.0);
        let inside = |x: u32, y: u32| {
            let own = px(&plain, W, x, y);
            (y - 3..(y + 4).min(H))
                .all(|v| (x.max(3) - 3..(x + 4).min(W)).all(|u| px(&plain, W, u, v) == own))
        };
        let (mut worst, mut held) = (0, 0);
        for y in 60..H {
            for x in 0..W {
                // The far quad's own pixels (and its scaled edge).
                if (200..280).contains(&x) && y < 80 {
                    continue;
                }
                if averaged && !inside(x, y) {
                    continue;
                }
                held += 1;
                let (a, b) = (px(&plain, W, x, y), px(&linear, W, x, y));
                worst = (0..3).map(|c| a[c].abs_diff(b[c])).fold(worst, u8::max);
            }
        }
        // The post stack's scene goes through half floats and back: a
        // pixel can round the other way.
        assert!(worst <= w.post as u8, "{w:?}: {worst}");
        assert!(held > 80_000, "{w:?}: {held}");
    }
}

/// What the post stack's linear scene does to an antialiased edge: the four
/// samples are averaged as light. White over black is 137, 188 and 225 at
/// one, two and three samples of four (sRGB of 0.25, 0.5, 0.75), where the
/// encoded average gave 64, 128 and 191.
#[test]
fn msaa_edges_average_light_in_a_linear_scene() {
    let _g = gpu();
    let Some(mut f) = fixture("edges") else {
        return;
    };
    f.r.upload_mesh(QUAD, quad(Color::WHITE, false));
    set_way(
        &mut f.r,
        Way {
            msaa: true,
            ..PLAIN
        },
    );
    let draw = |r: &mut PcRenderer| {
        r.set_post(Some(&PostSettings::DEFAULT));
        r.set_camera(&camera(H as f32));
        let m = Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, 0.0, 0.3),
            Vec3::new(3.0, 3.0, 3.0),
            Vec3::ZERO,
        );
        r.draw_model_matrix(QUAD, &m, Material::VertexLit, &UNLIT);
    };
    for (blend, levels) in [
        (LinearBlend::OFF, [0, 64, 128, 191, 255]),
        (SCENE, [0, 137, 188, 225, 255]),
    ] {
        f.r.begin_frame(Color::BLACK);
        f.r.set_linear_blend(Some(&blend));
        draw(&mut f.r);
        f.r.end_frame();
        let mut seen = [0; 5];
        for p in f.r.read_offscreen().as_chunks::<4>().0 {
            let k = levels.iter().position(|l: &u8| l.abs_diff(p[0]) <= 1);
            seen[k.unwrap_or_else(|| panic!("{blend:?}: {p:?}"))] += 1;
        }
        assert!(seen.iter().all(|&n| n > 10), "{blend:?}: {seen:?}");
    }
}

/// The post stack's and the engine's own work over a scene of linear light
/// is what it was over the encoded one: the same sums on the decoded value.
/// Opaque content, one sample a pixel; at most 1/255 apart. Multisampled,
/// scaled and sharpened, the edges average light (§4) and the insides of the
/// surfaces are held.
#[test]
fn the_effects_over_a_linear_scene_keep_their_picture() {
    let _g = gpu();
    let Some(mut f) = fixture("effects") else {
        return;
    };
    f.r.upload_mesh(QUAD, quad(Color::rgb(250, 240, 225), false));
    let fogged = Light {
        fog: Fog {
            color: Color::rgb(120, 130, 170),
            near: 3.0,
            far: 9.0,
        },
        dir: Vec3::new(0.4, -0.8, -0.45),
        ..trino_core::DEFAULT_LIGHT
    };
    let bright = |exposure, tonemap| PostSettings {
        exposure,
        tonemap,
        ..PostSettings::DEFAULT
    };
    type Effect = (&'static str, PostSettings, fn(&mut PcRenderer));
    let effects: [Effect; 9] = [
        ("nothing", PostSettings::DEFAULT, |_| {}),
        ("exposure", bright(1.7, Tonemap::Reinhard), |_| {}),
        ("tonemap", bright(0.8, Tonemap::Neutral), |_| {}),
        (
            "vignette",
            PostSettings {
                vignette: 0.6,
                ..PostSettings::DEFAULT
            },
            |_| {},
        ),
        (
            "bloom",
            PostSettings {
                bloom: Some(Bloom {
                    threshold: 0.2,
                    ..Bloom::DEFAULT
                }),
                ..PostSettings::DEFAULT
            },
            |_| {},
        ),
        ("shadow map", PostSettings::DEFAULT, |r| {
            r.set_shadows(Some(&ShadowSettings::default()));
        }),
        ("occlusion", PostSettings::DEFAULT, |r| {
            r.set_ambient_occlusion(Some(&AmbientOcclusion::DEFAULT));
        }),
        ("atmosphere", PostSettings::DEFAULT, |r| {
            r.set_atmosphere(Some(&Atmosphere {
                shafts: 0.4,
                sun: Vec3::new(0.1, 0.2, 1.0),
                ..Atmosphere::DUSK
            }));
        }),
        ("speed blur", PostSettings::DEFAULT, |r| {
            r.set_speed_blur(Some(&SpeedBlur {
                strength: 0.4,
                ..SpeedBlur::DEFAULT
            }));
        }),
    ];
    let flat = Mat34::from_rotation_scale_translation(
        Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
        Vec3::new(8.0, 8.0, 8.0),
        Vec3::ZERO,
    );
    let place = |r: &mut PcRenderer, floor: &ModelParams, casters: [&ModelParams; 3]| {
        r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 2.2, -5.0),
            target: Vec3::new(0.0, 0.6, 0.0),
            ..Camera3::DEFAULT
        });
        r.draw_model_matrix(BLOCK, &flat, Material::VertexLit, floor);
        let at = [(QUAD, -1.2, 0.6), (BLOCK, 0.2, -0.3), (QUAD, 1.5, 1.2)];
        for ((model, x, yaw), p) in at.into_iter().zip(casters) {
            let m = Mat34::from_rotation_scale_translation(
                Vec3::new(0.0, yaw, 0.0),
                Vec3::new(1.2, 1.2, 1.2),
                Vec3::new(x, 0.6, 0.4),
            );
            r.draw_model_matrix(model, &m, Material::VertexLit, p);
        }
    };
    let draw = |post: &PostSettings, effect: fn(&mut PcRenderer)| {
        let post = *post;
        move |r: &mut PcRenderer| {
            r.set_post(Some(&post));
            r.set_light(&fogged);
            effect(r);
            let caster = ModelParams {
                shadow: ShadowCast::Mesh,
                double_sided: true,
                ..ModelParams::DEFAULT
            };
            place(r, &ModelParams::DEFAULT, [&caster; 3]);
        }
    };
    // Each surface in a flat color of its own: where one is 4 pixels from
    // any other's edge.
    let flat_of = |g: u8| ModelParams {
        tint: Color::rgb(255, g, 255),
        double_sided: true,
        ..UNLIT
    };
    let ids = frame(&mut f, None, |r| {
        r.set_light(&trino_core::DEFAULT_LIGHT);
        let [a, b, c] = [200, 150, 100].map(flat_of);
        place(r, &flat_of(255), [&a, &b, &c]);
    });
    let inside: Vec<bool> = (0..H)
        .flat_map(|y| (0..W).map(move |x| (x, y)))
        .map(|(x, y)| {
            let own = px(&ids, W, x, y);
            (y.saturating_sub(4)..(y + 5).min(H))
                .all(|v| (x.saturating_sub(4)..(x + 5).min(W)).all(|u| px(&ids, W, u, v) == own))
        })
        .collect();
    assert!(inside.iter().filter(|i| **i).count() > 90_000);
    let bare = frame(&mut f, None, draw(&PostSettings::DEFAULT, |_| {}));
    for hw_tnl in [true, false] {
        for scale in [1.0, 0.5] {
            set_way(
                &mut f.r,
                Way {
                    hw_tnl,
                    scale,
                    ..PLAIN
                },
            );
            for (name, post, effect) in &effects {
                let old = frame(&mut f, None, draw(post, *effect));
                let new = frame(&mut f, Some(SCENE), draw(post, *effect));
                let t = f.r.frame_times();
                assert!(t.linear_blend_passes > 0 && t.linear_blend_copies == 0);
                if *name != "nothing" {
                    assert!(far(&bare, &old, 2) > 1000, "{name} shows");
                }
                // The half-size picture's upscale averages light: its
                // edges move, as the multisampled ones do.
                let n = far(&old, &new, 1);
                let worst = old.iter().zip(&new).map(|(a, b)| a.abs_diff(*b)).max();
                println!("{name}, hw {hw_tnl}, scale {scale}: {n} past 1, worst {worst:?}");
                let (few, by) = match (scale == 1.0, *name) {
                    // Its taps fall between the texels of an edge.
                    (true, "speed blur") => (3000, 5),
                    // Multiplied in light, exact at one value alone.
                    (true, "occlusion") => (64, 2),
                    // And a few of the bloom's.
                    (true, _) => (8, 2),
                    (false, _) => (9000, 32),
                };
                assert!(n <= few && worst <= Some(by), "{name}: {n}, {worst:?}");
            }
        }
        let way = Way {
            hw_tnl,
            msaa: true,
            scale: 0.75,
            sharpen: 0.8,
            ..PLAIN
        };
        set_way(&mut f.r, way);
        for (name, post, effect) in &effects {
            let old = frame(&mut f, None, draw(post, *effect));
            let new = frame(&mut f, Some(SCENE), draw(post, *effect));
            let (mut n, mut worst) = (0, 0);
            let pixels = old.as_chunks::<4>().0.iter().zip(new.as_chunks::<4>().0);
            for ((a, b), _) in pixels.zip(&inside).filter(|(_, inside)| **inside) {
                let by = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
                n += (by > 2) as u32;
                worst = worst.max(by);
            }
            println!("{name}, {way:?}: {n} insides past 2, worst {worst}");
            // The speed blur's streaks cross the edges into the insides.
            let (few, by) = if *name == "speed blur" {
                (1500, 10)
            } else {
                (0, 2)
            };
            assert!(
                n <= few && worst <= by,
                "{name}, {way:?}: {n} insides, by {worst}"
            );
        }
    }
}

/// How much of an opaque picture moves with its edges, for ADR 0068 §4:
/// printed, and held to edges alone.
#[test]
fn only_edges_move_in_an_opaque_multisampled_picture() {
    let _g = gpu();
    let Some(mut f) = fixture("edge-share") else {
        return;
    };
    set_way(
        &mut f.r,
        Way {
            msaa: true,
            ..PLAIN
        },
    );
    let draw = |r: &mut PcRenderer| {
        r.set_post(Some(&PostSettings::DEFAULT));
        r.set_camera(&camera(H as f32));
        // A field of turned leaves, dark green over the dark blue.
        for i in 0..60 {
            let (x, y) = ((i % 10) as f32 - 4.5, (i / 10) as f32 - 2.5);
            let m = Mat34::from_rotation_scale_translation(
                Vec3::new(0.0, 0.0, i as f32),
                Vec3::new(0.6, 0.3, 1.0),
                Vec3::new(x * 0.7, y * 0.6, 0.0),
            );
            r.draw_model_matrix(BLOCK, &m, Material::VertexLit, &UNLIT);
        }
    };
    let old = frame(&mut f, None, draw);
    let new = frame(&mut f, Some(SCENE), draw);
    let (mut moved, mut sum, mut worst) = (0, 0, 0);
    let (green, bg) = ([90, 140, 70], [BG.r, BG.g, BG.b]);
    for (a, b) in old.as_chunks::<4>().0.iter().zip(new.as_chunks::<4>().0) {
        let by = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
        if by > 1 {
            assert!(a[..3] != green && a[..3] != bg, "an inside moved: {a:?}");
            moved += 1;
            sum += u32::from(by);
            worst = worst.max(by);
            // Light's average is never the darker one.
            assert!((0..3).all(|c| b[c] + 1 >= a[c]), "{a:?} {b:?}");
        }
    }
    println!(
        "{:.2}% of the pixels, by {:.1} on average, {worst} at most",
        moved as f32 * 100.0 / (W * H) as f32,
        sum as f32 / moved as f32
    );
    assert!(moved > 1000 && worst < 40);
}

/// Blob and planar shadows are blended by the GPU, whose sum is now one of
/// light: their strength is translated so the darkening is what it was, to
/// 5/255 over dark, middling and bright floors.
#[test]
fn blob_and_planar_shadows_keep_their_strength_in_a_linear_scene() {
    let _g = gpu();
    let Some(mut f) = fixture("linear-shadows") else {
        return;
    };
    let flat = |y: f32, s: f32| {
        Mat34::from_rotation_scale_translation(
            Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
            Vec3::new(s, s, s),
            Vec3::new(0.0, y, 0.0),
        )
    };
    for floor in [
        Color::rgb(60, 60, 60),
        Color::rgb(90, 140, 70),
        Color::rgb(180, 170, 150),
        Color::rgb(245, 245, 245),
    ] {
        f.r.upload_mesh(BLOCK, quad(floor, false));
        for (tier, shadow, msaa) in [
            (ShadowTier::Blob, ShadowCast::Blob { radius: 0.8 }, false),
            (ShadowTier::Planar, ShadowCast::Mesh, false),
            (ShadowTier::Blob, ShadowCast::Blob { radius: 0.8 }, true),
            (ShadowTier::Planar, ShadowCast::Mesh, true),
        ] {
            set_way(&mut f.r, Way { msaa, ..PLAIN });
            let draw = |shadow: ShadowCast| {
                move |r: &mut PcRenderer| {
                    r.set_post(Some(&PostSettings::DEFAULT));
                    r.set_camera(&Camera3 {
                        eye: Vec3::new(0.0, 3.0, -4.0),
                        target: Vec3::ZERO,
                        ..Camera3::DEFAULT
                    });
                    r.set_shadows(Some(&ShadowSettings {
                        tier_max: tier,
                        ..ShadowSettings::default()
                    }));
                    r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
                    r.draw_model_matrix(BLOCK, &flat(0.0, 6.0), Material::VertexLit, &UNLIT);
                    let caster = ModelParams { shadow, ..UNLIT };
                    r.draw_model_matrix(BLOCK, &flat(1.0, 0.6), Material::VertexLit, &caster);
                }
            };
            let bare = frame(&mut f, None, draw(ShadowCast::None));
            let old = frame(&mut f, None, draw(shadow));
            let new = frame(&mut f, Some(SCENE), draw(shadow));
            assert!(far(&bare, &old, 8) > 200, "{tier:?}: a shadow shows");
            let worst = old.iter().zip(&new).map(|(a, b)| a.abs_diff(*b)).max();
            let n = far(&old, &new, 5);
            println!("{tier:?} over {floor:?}, msaa {msaa}: {worst:?}, {n} past 5");
            // Multisampled, the edges of the caster and of the planar
            // shadow average light.
            let few = if msaa { 600 } else { 0 };
            assert!(n <= few, "{tier:?} over {floor:?}, msaa {msaa}: {n}");
        }
    }
}

/// A blob, a planar shadow and a shadow map: the engine's own darkening was
/// tuned on encoded values and stays there, whatever is asked. The caster is
/// translucent and follows a linear panel, so nothing else in its batch puts
/// the frame back in encoded values.
#[test]
fn shadows_keep_their_curve() {
    let _g = gpu();
    let Some(mut f) = fixture("shadows") else {
        return;
    };
    let flat = |y: f32, z: f32, s: f32| {
        Mat34::from_rotation_scale_translation(
            Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
            Vec3::new(s, s, s),
            Vec3::new(0.0, y, z),
        )
    };
    for tier in [ShadowTier::Blob, ShadowTier::Planar, ShadowTier::Map] {
        for w in ways().into_iter().filter(|w| !w.post && w.scale == 1.0) {
            set_way(&mut f.r, w);
            let draw = |cast: Option<ShadowCast>| {
                move |r: &mut PcRenderer| {
                    r.set_camera(&Camera3 {
                        eye: Vec3::new(0.0, 3.0, -4.0),
                        target: Vec3::ZERO,
                        ..Camera3::DEFAULT
                    });
                    r.set_shadows(Some(&ShadowSettings {
                        tier_max: tier,
                        ..ShadowSettings::default()
                    }));
                    r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
                    r.draw_model_matrix(BLOCK, &flat(0.0, 0.0, 6.0), Material::VertexLit, &UNLIT);
                    r.fill_rect(Rect::new(0.0, 0.0, 20.0, 20.0), WARM);
                    if let Some(shadow) = cast {
                        let caster = ModelParams { shadow, ..UNLIT };
                        r.draw_model_matrix(
                            QUAD,
                            &flat(1.0, 0.0, 1.0),
                            Material::VertexLit,
                            &caster,
                        );
                    }
                }
            };
            let cast = match tier {
                ShadowTier::Blob => ShadowCast::Blob { radius: 0.8 },
                _ => ShadowCast::Mesh,
            };
            let floor = frame(&mut f, None, draw(None));
            let bare = frame(&mut f, None, draw(Some(ShadowCast::None)));
            let old = frame(&mut f, None, draw(Some(cast)));
            let new = frame(&mut f, Some(LinearBlend::ALL), draw(Some(cast)));
            // Where the shadow falls and nothing translucent is.
            let at = |b: &[u8], i: usize| [b[i * 4], b[i * 4 + 1], b[i * 4 + 2]];
            let shaded: Vec<usize> = (0..(W * H) as usize)
                .filter(|&i| at(&floor, i) == at(&bare, i) && at(&old, i) != at(&bare, i))
                .collect();
            assert!(shaded.len() > 200, "{tier:?} {w:?}: a shadow shows");
            for i in shaded {
                assert_eq!(at(&old, i), at(&new, i), "{tier:?} {w:?}: pixel {i}");
            }
        }
    }
}

/// A textured billboard whose empty texels are cut out blends the others:
/// alpha 180 of (255, 210, 63) over the background is (219, 180, 59).
#[test]
fn a_cut_out_billboard_blends_in_linear_light() {
    let _g = gpu();
    let Some(mut f) = fixture("cutout") else {
        return;
    };
    // The left half empty.
    let texels: Vec<u8> = (0..64)
        .flat_map(|i| [255, 210, 63, if i % 8 < 4 { 0 } else { 180 }])
        .collect();
    f.r.upload_sprite(PANEL, 8, 8, &texels);
    let want = lit::over(BG, Color::rgba(255, 210, 63, 180));
    assert_near([want.r, want.g, want.b, 255], [219, 180, 59], 1, "by hand");
    for w in ways() {
        set_way(&mut f.r, w);
        let buf = frame(&mut f, Some(SCENE), |r| {
            r.set_post(w.post.then_some(&PostSettings::DEFAULT));
            r.set_camera(&camera(H as f32));
            r.draw_billboard(
                PANEL,
                Vec3::ZERO,
                &BillboardParams {
                    size: Vec2::new(1.5, 1.5),
                    ..BillboardParams::DEFAULT
                },
            );
        });
        let half = px(&buf, W, 264, 135);
        assert_near(half, [219, 180, 59], 1, &format!("{w:?}"));
        let empty = px(&buf, W, 216, 135);
        assert_near(empty, [BG.r, BG.g, BG.b], 1, &format!("empty, {w:?}"));
    }
}

/// A translucent metal mirrors its surroundings (ADR 0069) under linear
/// blending as it does without: the twins are kept with the reflection's
/// code and without it.
#[test]
fn a_translucent_metal_keeps_its_reflection() {
    let _g = gpu();
    let Some(mut f) = fixture("mirror") else {
        return;
    };
    let mirror = LinearLight {
        ambient: Ambient::Flat(Vec3::new(0.3, 0.3, 0.4)),
        reflection: Reflection {
            sky: Vec3::new(0.2, 0.5, 1.0),
            horizon: Vec3::new(0.9, 0.7, 0.5),
            ground: Vec3::new(0.1, 0.05, 0.02),
            strength: 1.0,
            grazing: 0.0,
        },
        ..LinearLight::DEFAULT
    };
    let dull = LinearLight {
        reflection: Reflection::OFF,
        ..mirror
    };
    // Issue #247's terms are a third set of twins.
    let measured = LinearLight {
        reflection: Reflection {
            grazing: 1.0,
            ..mirror.reflection
        },
        metal_shine: 1.0,
        ..mirror
    };
    let metal = ModelParams {
        gloss: 100,
        metal: 255,
        tint: Color::rgba(255, 255, 255, 254),
        ..ModelParams::DEFAULT
    };
    // Leaning back, so it faces the sky.
    let m = Mat34::from_rotation_scale_translation(
        Vec3::new(0.5, 0.0, 0.0),
        Vec3::new(2.0, 2.0, 2.0),
        Vec3::ZERO,
    );
    let eye = camera(H as f32).eye;
    let surface = lit::LinearSurface {
        pos: Vec3::ZERO,
        normal: m.transform_dir(Vec3::new(0.0, 0.0, -1.0)).normalized(),
        albedo: lit::linear(Color::rgb(90, 140, 70)),
        emissive: Vec3::ZERO,
        gloss: 100.0 / 255.0,
        metal: 1.0,
    };
    let shade = |l: &LinearLight| {
        let scene = lit::LinearScene {
            linear: l,
            sun_dir: trino_core::DEFAULT_LIGHT.dir.normalized(),
            locals: &[],
            wetness: 0.0,
            eye,
        };
        let c = lit::display(lit::shade_linear(&surface, &scene, 1.0));
        [c.r, c.g, c.b]
    };
    let (shiny, flat) = (shade(&mirror), shade(&dull));
    let own = shade(&measured);
    assert!(own[2].abs_diff(shiny[2]) > 5, "{own:?} against {shiny:?}");
    assert!(
        shiny[2].abs_diff(flat[2]) > 10,
        "{shiny:?} against {flat:?}"
    );
    for w in ways() {
        set_way(&mut f.r, w);
        for blend in [Some(LinearBlend::ALL), None] {
            // On, off and on: neither set of twins stands in for the other.
            for (light, want) in [
                (&mirror, shiny),
                (&dull, flat),
                (&measured, own),
                (&mirror, shiny),
            ] {
                let buf = frame(&mut f, blend, |r| {
                    r.set_post(w.post.then_some(&PostSettings::DEFAULT));
                    r.set_camera(&camera(H as f32));
                    r.set_light(&trino_core::DEFAULT_LIGHT);
                    r.set_linear_light(Some(light));
                    r.draw_model_matrix(BLOCK, &m, Material::VertexLit, &metal);
                });
                let what = format!("{blend:?}, {w:?}");
                assert_near(px(&buf, W, 240, 135), want, 3, &what);
            }
        }
    }
}

/// The copy route keeps one target per size: a scaled scene, the picture
/// and a camera's texture in one frame make three, once, and give them
/// back when no frame needs them.
#[test]
fn copy_targets_are_made_once_for_each_size() {
    let _g = gpu();
    let Some(mut f) = fixture("copy-targets") else {
        return;
    };
    let target = RenderTarget::new("targets/linear-blend-small", 200, 100);
    set_way(
        &mut f.r,
        Way {
            copies: true,
            scale: 0.5,
            ..PLAIN
        },
    );
    let draw = |r: &mut PcRenderer| {
        assert!(r.begin_target(&target, BG));
        r.fill_rect(Rect::new(10.0, 10.0, 40.0, 40.0), WARM);
        r.end_target();
        r.set_camera(&camera(H as f32));
        r.draw_model_matrix(QUAD, &at(0.0, 0.0, 0.0), Material::VertexLit, &UNLIT);
        r.fill_rect(Rect::new(10.0, 10.0, 40.0, 40.0), WARM);
    };
    for k in 0..10 {
        frame(&mut f, Some(LinearBlend::ALL), draw);
        assert_eq!(f.r.linear_blend_targets_made(), 3, "frame {k}");
    }
    // A scaled size is even.
    let texels = W * H + (W / 2) * (H / 2 - 1) + 200 * 100;
    assert_eq!(f.r.linear_blend_bytes(), Some(u64::from(texels * 4)));
    for _ in 0..40 {
        frame(&mut f, None, draw);
    }
    assert_eq!(f.r.linear_blend_bytes(), Some(0), "given back");
}

/// Asking for `scene` is what makes the post stack's scene linear, not
/// what is left in view of the draws made under it: a glow that is culled
/// must not change every antialiased edge of the picture.
#[test]
fn a_glow_out_of_view_leaves_the_edges_alone() {
    let _g = gpu();
    let Some(mut f) = fixture("asked") else {
        return;
    };
    f.r.upload_mesh(BLOCK, quad(Color::WHITE, false));
    let turned = Mat34::from_rotation_scale_translation(
        Vec3::new(0.0, 0.0, 0.3),
        Vec3::new(2.0, 2.0, 2.0),
        Vec3::ZERO,
    );
    // The block, then a glow at `x` with `scene` on around it alone.
    let shot = |f: &mut Fixture, glow: Option<f32>, asked: bool| {
        frame(f, None, |r| {
            r.set_post(Some(&PostSettings::DEFAULT));
            r.set_camera(&camera(H as f32));
            r.draw_model_matrix(BLOCK, &turned, Material::VertexLit, &UNLIT);
            if asked {
                r.set_linear_blend(Some(&SCENE));
            }
            if let Some(x) = glow {
                r.draw_model_matrix(QUAD, &at(x, 0.0, 0.0), Material::VertexLit, &UNLIT);
            }
            r.set_linear_blend(None);
        })
    };
    // Around the block, clear of the glow in view (at x = 3).
    let edges = |b: &[u8]| -> Vec<[u8; 4]> {
        (0..H)
            .flat_map(|y| (120..360).map(move |x| (x, y)))
            .map(|(x, y)| px(b, W, x, y))
            .collect()
    };
    for hw_tnl in [true, false] {
        set_way(
            &mut f.r,
            Way {
                msaa: true,
                hw_tnl,
                ..PLAIN
            },
        );
        let old = edges(&shot(&mut f, None, false));
        let seen = shot(&mut f, Some(3.0), true);
        assert_near(px(&seen, W, 432, 135), OVER, 1, "the glow");
        let seen = edges(&seen);
        let moved = old.iter().zip(&seen).filter(|(a, b)| a != b).count();
        assert!(moved > 200, "hw {hw_tnl}: linear edges differ: {moved}");
        for (what, glow) in [("out of view", Some(50.0)), ("never drawn", None)] {
            let b = edges(&shot(&mut f, glow, true));
            assert!(b == seen, "hw {hw_tnl}: a glow {what} moved the edges");
        }
    }
}

/// A HUD that must not depend on what 3D is in view (ADR 0068 §4): drawn
/// after the 3D, or with the three switches together.
#[test]
fn a_steady_panel_does_not_follow_the_last_model_in_view() {
    let _g = gpu();
    let Some(mut f) = fixture("steady") else {
        return;
    };
    // The panel, before or after a model at `x`.
    let shot = |f: &mut Fixture, blend: LinearBlend, x: f32, after: bool| {
        let buf = frame(f, Some(blend), |r| {
            r.set_post(Some(&PostSettings::DEFAULT));
            r.set_camera(&camera(H as f32));
            let panel = |r: &mut PcRenderer| r.fill_rect(Rect::new(10.0, 10.0, 40.0, 40.0), WARM);
            if !after {
                panel(r);
            }
            r.draw_model_matrix(BLOCK, &at(x, 0.0, 0.0), Material::VertexLit, &UNLIT);
            if after {
                panel(r);
            }
        });
        px(&buf, W, 30, 30)
    };
    for hw_tnl in [true, false] {
        f.r.set_hw_tnl(hw_tnl);
        for (what, x) in [("in view", 0.0), ("out of view", 50.0)] {
            let what = format!("{what}, hw {hw_tnl}");
            assert_near(shot(&mut f, SCENE, x, true), OVER_ENCODED, 1, &what);
            assert_near(shot(&mut f, LinearBlend::ALL, x, true), OVER, 1, &what);
            assert_near(shot(&mut f, LinearBlend::ALL, x, false), OVER, 1, &what);
        }
    }
}

/// `scene` asked for in a render target is the target's: the screen's own
/// scene stays the encoded one, unless the switch is left on.
#[test]
fn asking_in_a_render_target_leaves_the_screen_alone() {
    let _g = gpu();
    let Some(mut f) = fixture("target-only") else {
        return;
    };
    let target = RenderTarget::new("targets/linear-blend-own", 100, 100);
    f.r.set_msaa(true);
    f.r.upload_mesh(BLOCK, quad(Color::WHITE, false));
    let turned = Mat34::from_rotation_scale_translation(
        Vec3::new(0.0, 0.0, 0.3),
        Vec3::new(2.0, 2.0, 2.0),
        Vec3::ZERO,
    );
    let shot = |f: &mut Fixture, asked: bool, left_on: bool| {
        let buf = frame(f, None, |r| {
            r.set_post(Some(&PostSettings::DEFAULT));
            assert!(r.begin_target(&target, BG));
            r.set_camera(&camera(100.0));
            r.set_linear_blend(asked.then_some(&SCENE));
            r.draw_model_matrix(QUAD, &at(0.0, 0.0, 0.0), Material::VertexLit, &UNLIT);
            if !left_on {
                r.set_linear_blend(None);
            }
            r.end_target();
            r.set_camera(&camera(H as f32));
            r.draw_model_matrix(BLOCK, &turned, Material::VertexLit, &UNLIT);
        });
        let own = f.r.read_target(&target).unwrap();
        (buf, px(&own, 100, 50, 50))
    };
    let (old, own) = shot(&mut f, false, false);
    assert_near(own, OVER_ENCODED, 1, "encoded target");
    let (new, own) = shot(&mut f, true, false);
    assert_near(own, OVER, 1, "linear target");
    assert!(new == old, "the screen moved");
    let (new, _) = shot(&mut f, true, true);
    assert!(far(&new, &old, 8) > 200, "left on, it is the screen's too");
}

/// The scene's second color goes as the copy targets do: 30 frames after
/// the last one that used it, with the post stack still on.
#[test]
fn the_second_scene_color_is_given_back() {
    let _g = gpu();
    let Some(mut f) = fixture("spare") else {
        return;
    };
    let draw = |r: &mut PcRenderer| {
        r.set_post(Some(&PostSettings::DEFAULT));
        r.set_atmosphere(Some(&Atmosphere::DUSK));
        r.set_camera(&camera(H as f32));
        r.draw_model_matrix(BLOCK, &at(0.0, 0.0, 0.0), Material::VertexLit, &UNLIT);
    };
    let one = Some(u64::from(W * H * 8));
    // Kept while it is used.
    for k in 0..40 {
        frame(&mut f, Some(SCENE), draw);
        assert_eq!(f.r.linear_blend_bytes(), one, "frame {k}");
    }
    let linear = frame(&mut f, Some(SCENE), draw);
    for k in 1..=30 {
        frame(&mut f, None, draw);
        assert_eq!(f.r.linear_blend_bytes(), one, "{k} frames after");
    }
    frame(&mut f, None, draw);
    assert_eq!(f.r.linear_blend_bytes(), Some(0), "given back");
    // And made again when it is asked for.
    assert!(frame(&mut f, Some(SCENE), draw) == linear);
    assert_eq!(f.r.linear_blend_bytes(), one);
}

/// Everything at once: a neutral post stack changes no number, so its
/// linear scene shows what the 8-bit picture does through its sRGB view.
/// Every kind of draw is in it, opaque ones included, so a pipeline left
/// without its twin shows.
#[test]
fn a_neutral_post_stack_draws_the_same_frame() {
    let _g = gpu();
    let Some(mut f) = fixture("neutral") else {
        return;
    };
    let atlas = atlas_of(common::font());
    let (aw, ah) = f.atlas;
    f.r.upload_sprite(atlas, aw, ah, &[255].repeat((aw * ah * 4) as usize));
    // Opaque and empty halves: a cut-out model.
    let cut: Vec<u8> = (0..64)
        .flat_map(|i| [200, 150, 90, if i % 8 < 4 { 0 } else { 255 }])
        .collect();
    f.r.upload_sprite(PANEL, 8, 8, &cut);
    let font = f.font;
    let linear_light = LinearLight {
        ambient: Ambient::Flat(Vec3::new(0.3, 0.3, 0.4)),
        ..LinearLight::from_light(&trino_core::DEFAULT_LIGHT)
    };
    let draw = |post: bool, tier: bool| {
        move |r: &mut PcRenderer| {
            r.set_post(post.then_some(&PostSettings::DEFAULT));
            r.set_camera(&Camera3 {
                eye: Vec3::new(0.0, 1.6, -5.0),
                target: Vec3::ZERO,
                ..Camera3::DEFAULT
            });
            r.set_light(&trino_core::DEFAULT_LIGHT);
            r.set_linear_light(tier.then_some(&linear_light));
            r.set_water(1.5, &[]);
            // Under the 3D: free triangles and an outlined text that fades.
            let v = |x: f32, y: f32| Vertex2d {
                pos: Vec2::new(x, y),
                uv: Vec2::ZERO,
                color: Color::rgba(220, 180, 60, 120),
            };
            r.draw_triangles_2d(None, &[v(10.0, 10.0), v(110.0, 10.0), v(10.0, 90.0)]);
            let p = TextParams {
                scale: 6.0,
                tint: Color::rgba(255, 240, 200, 110),
                ..TextParams::DEFAULT
            };
            let fx = TextFx {
                outline: Some(TextOutline {
                    width: 2.0,
                    color: Color::rgb(200, 60, 40),
                }),
                ..TextFx::default()
            };
            r.draw_text_fx(font, Vec2::new(380.0, 20.0), "AB", &p, &fx, &mut |_| {
                GlyphPose::default()
            });
            let turned = |x: f32, z: f32, yaw: f32| {
                Mat34::from_rotation_scale_translation(
                    Vec3::new(0.0, yaw, 0.0),
                    Vec3::new(1.2, 1.2, 1.2),
                    Vec3::new(x, 0.7, z),
                )
            };
            let gloss = ModelParams {
                gloss: 150,
                ..ModelParams::DEFAULT
            };
            let cutout = |p| ModelParams {
                texture: Some(PANEL),
                ..p
            };
            let glass = ModelParams {
                tint: Color::rgba(255, 255, 255, 180),
                ..gloss
            };
            let glow = ModelParams {
                blend: Blend::Add,
                ..glass
            };
            for (model, m, p) in [
                (BLOCK, turned(-2.1, 0.6, 0.4), ModelParams::DEFAULT),
                (BLOCK, turned(-0.8, 0.6, 0.3), gloss),
                (TEXTURED, turned(0.6, 0.6, 0.0), cutout(UNLIT)),
                (TEXTURED, turned(2.0, 0.6, -0.2), cutout(gloss)),
                (BLOCK, turned(-1.4, -0.4, 0.5), glass),
                (BLOCK, turned(1.4, -0.4, -0.4), glow),
            ] {
                r.draw_model_matrix(model, &m, Material::VertexLit, &p);
            }
            let water = ModelParams {
                water: Some(Water::DEFAULT),
                ..ModelParams::DEFAULT
            };
            let m = Mat34::from_rotation_scale_translation(
                Vec3::ZERO,
                Vec3::new(6.0, 1.0, 5.0),
                Vec3::new(0.0, 0.1, 0.0),
            );
            r.draw_model_matrix(POND, &m, Material::VertexLit, &water);
            r.draw_billboard(
                WARM_TEX,
                Vec3::new(0.0, 1.7, -0.5),
                &BillboardParams::DEFAULT,
            );
            // Over it.
            r.fill_rect(Rect::new(10.0, 230.0, 200.0, 30.0), WARM);
        }
    };
    for hw_tnl in [true, false] {
        for tier in [false, true] {
            for msaa in [false, true] {
                set_way(
                    &mut f.r,
                    Way {
                        hw_tnl,
                        msaa,
                        ..PLAIN
                    },
                );
                let what = format!("hw {hw_tnl}, linear light {tier}, msaa {msaa}");
                let picture = frame(&mut f, Some(LinearBlend::ALL), draw(false, tier));
                assert_eq!(f.r.frame_times().linear_blend_copies, 0);
                let scene = frame(&mut f, Some(LinearBlend::ALL), draw(true, tier));
                if hw_tnl && !msaa {
                    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../../target/evidence/linear-blend");
                    let name = format!("neutral_{}.png", if tier { "lit" } else { "base" });
                    write_png(&dir.join(name), W, H, &scene);
                }
                let n = far(&picture, &scene, 2);
                println!("{what}: {n} pixels past 2");
                // Multisampled, the edges average light (§4): a thin
                // share of the picture.
                let few = if msaa { 2000 } else { 8 };
                assert!(n <= few, "{what}: {n} pixels");
            }
        }
    }
}

/// Water over a background is a share of its color: drawn encoded over
/// black and over white it gives both, and the linear scene's sum over a
/// third background is worked out from them.
#[test]
fn water_blends_in_linear_light() {
    let _g = gpu();
    let Some(mut f) = fixture("water") else {
        return;
    };
    let shot = |f: &mut Fixture, bg: Color, blend: LinearBlend, post: bool| {
        f.r.begin_frame(bg);
        f.r.set_linear_blend(Some(&blend));
        f.r.set_post(post.then_some(&PostSettings::DEFAULT));
        f.r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 3.0, -3.0),
            target: Vec3::ZERO,
            ..Camera3::DEFAULT
        });
        f.r.set_light(&trino_core::DEFAULT_LIGHT);
        f.r.set_water(1.5, &[]);
        let water = ModelParams {
            water: Some(Water::DEFAULT),
            ..ModelParams::DEFAULT
        };
        let m = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(4.0, 1.0, 4.0),
            Vec3::ZERO,
        );
        f.r.draw_model_matrix(POND, &m, Material::VertexLit, &water);
        f.r.end_frame();
        f.r.read_offscreen()
    };
    for hw_tnl in [true, false] {
        for msaa in [false, true] {
            for post in [false, true] {
                let what = format!("hw {hw_tnl}, msaa {msaa}, post {post}");
                set_way(
                    &mut f.r,
                    Way {
                        hw_tnl,
                        msaa,
                        ..PLAIN
                    },
                );
                let black = shot(&mut f, Color::BLACK, LinearBlend::OFF, false);
                let white = shot(&mut f, Color::WHITE, LinearBlend::OFF, false);
                let old = shot(&mut f, BG, LinearBlend::OFF, post);
                let new = shot(&mut f, BG, SCENE, post);
                let (mut held, mut shown) = (0, 0);
                for y in (100..180).step_by(7) {
                    for x in (160..320).step_by(7) {
                        let (k, w) = (px(&black, W, x, y), px(&white, W, x, y));
                        // Over white less over black is what shows through.
                        let clear = (0..3).map(|c| (w[c] - k[c]) as f32).sum::<f32>() / 765.0;
                        let a = 1.0 - clear;
                        assert!(a > 0.3 && a < 0.95, "{what}: alpha {a}");
                        let src = |c: usize| (k[c] as f32 / a / 255.0).min(1.0);
                        let behind = lit::linear(BG);
                        let front = [0, 1, 2].map(|c| trino_core::post::decode(src(c)));
                        let want = lit::display(
                            Vec3::new(front[0], front[1], front[2]) * a + behind * (1.0 - a),
                        );
                        let want = [want.r, want.g, want.b];
                        assert_near(px(&new, W, x, y), want, 3, &format!("{what}: {x}, {y}"));
                        held += 1;
                        let o = px(&old, W, x, y);
                        shown += (0..3).any(|c| o[c].abs_diff(want[c]) > 6) as u32;
                    }
                }
                assert!(held > 200 && shown * 2 > held, "{what}: {shown} of {held}");
            }
        }
    }
}

/// A translucent sprite with a bilinear filter in an atlas region
/// (`SpriteParams::filter`, ADR 0070): the filter mixes the texels as they
/// are stored, color and alpha, and never the region's neighbors; the
/// blender then mixes the result in linear light. Under the 3D and over it.
#[test]
fn a_filtered_sprite_blends_in_linear_light() {
    let _g = gpu();
    let Some(mut f) = fixture("filtered") else {
        return;
    };
    // A 4×4 region, two columns faint and warm and two of a stronger blue,
    // in an atlas of opaque green.
    const LEFT: [u8; 4] = [255, 210, 63, 60];
    const RIGHT: [u8; 4] = [40, 90, 200, 180];
    let texels: Vec<u8> = (0..256)
        .flat_map(|i| match (i % 16, i / 16) {
            (4..6, 4..8) => LEFT,
            (6..8, 4..8) => RIGHT,
            _ => [0, 255, 0, 255],
        })
        .collect();
    f.r.upload_sprite(PANEL, 16, 16, &texels);
    const SCALE: u32 = 16;
    let sprite = SpriteParams {
        region: Some(Rect::new(4.0, 4.0, 4.0, 4.0)),
        scale: Vec2::new(SCALE as f32, SCALE as f32),
        filter: TexFilter::Bilinear,
        ..SpriteParams::DEFAULT
    };
    // The picture `x` pixels into the sprite, worked out by hand: between
    // the centers of the second and third columns the texel is a mix.
    let want = |x: u32, linear: bool| {
        let t = ((x as f32 + 0.5) / SCALE as f32 - 1.5).clamp(0.0, 1.0);
        let texel: [f32; 4] = std::array::from_fn(|c| {
            (LEFT[c] as f32 + (RIGHT[c] as f32 - LEFT[c] as f32) * t) / 255.0
        });
        let a = texel[3];
        [BG.r, BG.g, BG.b]
            .map(|v| v as f32 / 255.0)
            .iter()
            .zip(texel)
            .map(|(&b, s)| {
                use trino_core::post::{decode, encode};
                let v = if linear {
                    encode(decode(s) * a + decode(b) * (1.0 - a))
                } else {
                    s * a + b * (1.0 - a)
                };
                (v * 255.0).round() as u8
            })
            .collect::<Vec<u8>>()
    };
    for w in ways().into_iter().filter(|w| w.scale == 1.0 && !w.dynres) {
        set_way(&mut f.r, w);
        for blend in [LinearBlend::ALL, LinearBlend::OFF] {
            let buf = frame(&mut f, Some(blend), |r| {
                r.set_post(w.post.then_some(&PostSettings::DEFAULT));
                r.set_camera(&camera(H as f32));
                r.draw_sprite(PANEL, Vec2::new(20.0, 20.0), &sprite);
                r.draw_model_matrix(BLOCK, &at(0.0, 0.0, 0.0), Material::VertexLit, &UNLIT);
                r.draw_sprite(PANEL, Vec2::new(20.0, 180.0), &sprite);
            });
            for (name, top) in [("under the 3D", 20), ("over it", 180)] {
                for x in 0..4 * SCALE {
                    let want = want(x, blend.is_on());
                    // Its first and last rows show the green if anything does.
                    for y in [0, 31, 4 * SCALE - 1] {
                        let what = format!("{name}, {blend:?}, {w:?}: {x}, {y}");
                        let got = px(&buf, W, 20 + x, top + y);
                        assert_near(got, [want[0], want[1], want[2]], 2, &what);
                    }
                }
            }
        }
    }
}

/// The occlusion alone (`AoView::Mask`) is the same grey over a linear
/// scene.
#[test]
fn the_occlusion_mask_is_the_same_picture() {
    let _g = gpu();
    let Some(mut f) = fixture("mask") else {
        return;
    };
    f.r.set_ao_view(AoView::Mask);
    let draw = |r: &mut PcRenderer| {
        r.set_post(Some(&PostSettings::DEFAULT));
        r.set_ambient_occlusion(Some(&AmbientOcclusion::DEFAULT));
        corner(r);
    };
    for msaa in [false, true] {
        set_way(&mut f.r, Way { msaa, ..PLAIN });
        let old = frame(&mut f, None, draw);
        let new = frame(&mut f, Some(SCENE), draw);
        assert!(f.r.frame_times().linear_blend_passes > 0);
        let grey = old.as_chunks::<4>().0.iter();
        let grey = grey.filter(|p| (40..230).contains(&p[0])).count();
        assert!(grey > 300, "msaa {msaa}: the mask shows: {grey}");
        assert_eq!(far(&old, &new, 1), 0, "msaa {msaa}");
    }
}

/// Over a linear scene the occlusion multiplies the light where it lies: no
/// second scene color is made, and each pixel is near the *encoded* product
/// of its color and the mask's grey, from dark colors to white and at the
/// strongest intensity.
#[test]
fn the_occlusion_darkens_a_linear_scene_in_place() {
    let _g = gpu();
    let Some(mut f) = fixture("in-place") else {
        return;
    };
    let strong = AmbientOcclusion {
        intensity: 2.0,
        ..AmbientOcclusion::DEFAULT
    };
    let draw = |grey: u8, ao: bool| {
        move |r: &mut PcRenderer| {
            r.set_post(Some(&PostSettings::DEFAULT));
            r.set_ambient_occlusion(ao.then_some(&strong));
            corner_in(r, Color::rgb(grey, grey, grey));
        }
    };
    for msaa in [false, true] {
        set_way(&mut f.r, Way { msaa, ..PLAIN });
        f.r.set_ao_view(AoView::Mask);
        let mask = frame(&mut f, Some(SCENE), draw(255, true));
        assert_eq!(f.r.scene_memory().second, 0, "msaa {msaa}: the mask");
        f.r.set_ao_view(AoView::Game);
        let darkest = mask.as_chunks::<4>().0.iter().map(|p| p[0]).min();
        assert!(darkest < Some(60), "a strong occlusion: {darkest:?}");
        let mut brightest = 0;
        for grey in [0, 12, 26, 51, 90, 128, 200, 255] {
            let bare = frame(&mut f, Some(SCENE), draw(grey, false));
            let got = frame(&mut f, Some(SCENE), draw(grey, true));
            assert_eq!(f.r.scene_memory().second, 0, "msaa {msaa}: no second color");
            let (mut dark, mut worst) = (0, 0.0f32);
            for ((bare, got), ao) in bare.iter().zip(&got).zip(&mask) {
                let want = *bare as f32 * (*ao as f32 / 255.0);
                worst = worst.max((want - *got as f32).abs());
                dark += (*bare > got.saturating_add(4)) as u32;
                brightest = brightest.max(*bare);
            }
            println!("msaa {msaa}, {grey}: {dark} darkened, worst {worst}");
            assert!(grey < 20 || dark > 1000, "{grey}: it shows ({dark})");
            // (4 of the sum's, and the rounding of the two pictures.)
            assert!(worst <= 5.0, "msaa {msaa}, {grey}: {worst}");
        }
        assert!(brightest > 200, "up to a bright color: {brightest}");
    }
}

/// A block standing on a floor: a corner for the occlusion.
fn corner(r: &mut PcRenderer) {
    corner_in(r, UNLIT.tint);
}

/// [`corner`] in one tint.
fn corner_in(r: &mut PcRenderer, tint: Color) {
    let look = ModelParams { tint, ..UNLIT };
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 2.2, -5.0),
        target: Vec3::new(0.0, 0.6, 0.0),
        ..Camera3::DEFAULT
    });
    let flat = Mat34::from_rotation_scale_translation(
        Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
        Vec3::new(8.0, 8.0, 8.0),
        Vec3::ZERO,
    );
    r.draw_model_matrix(BLOCK, &flat, Material::VertexLit, &look);
    let wall = Mat34::from_rotation_scale_translation(
        Vec3::ZERO,
        Vec3::new(4.0, 2.0, 1.0),
        Vec3::new(0.0, 1.0, 1.0),
    );
    r.draw_model_matrix(BLOCK, &wall, Material::VertexLit, &look);
}

/// An adapter without float targets (some WebGL2 browsers) keeps the post
/// stack's scene in 8 bits: it holds encoded values, and its linear draws
/// go through the view or the copies, as without the post stack.
#[test]
fn an_8_bit_post_scene_blends_in_linear_light_too() {
    let _g = gpu();
    let Some(mut f) = fixture("no-float") else {
        return;
    };
    f.r.disable_float_targets();
    f.r.upload_sprite(SpriteId(FILL), 4, 4, &[255; 64]);
    let font = f.font;
    for w in ways().into_iter().filter(|w| w.post) {
        set_way(&mut f.r, w);
        for blend in [LinearBlend::ALL, SCENE, LinearBlend::OFF] {
            let buf = frame(&mut f, Some(blend), |r| {
                r.set_post(Some(&PostSettings::DEFAULT));
                card(r, font, H);
            });
            // `false`: each class keeps its own switch under the 3D too.
            check_card(&buf, W, blend, false, &format!("{blend:?}, {w:?}"));
            let t = f.r.frame_times();
            assert_eq!(t.post_passes, 1);
            assert_eq!(t.linear_blend_copies > 0, w.copies && blend.is_on());
        }
    }
}

/// Water, lit and linear-lit translucent draws and cut-out billboards: the
/// view and the copies give one picture, and so do both T&L paths.
#[test]
fn both_routes_and_both_tnl_paths_draw_one_picture() {
    let _g = gpu();
    let Some(mut f) = fixture("routes") else {
        return;
    };
    let soft: Vec<u8> = (0..256u32)
        .flat_map(|i| {
            let (x, y) = ((i % 16) as f32 - 7.5, (i / 16) as f32 - 7.5);
            let a = (1.2 - (x * x + y * y).sqrt() / 8.0).clamp(0.0, 1.0);
            [255, 220, 160, (a * 255.0) as u8]
        })
        .collect();
    f.r.upload_sprite(PANEL, 16, 16, &soft);
    let light = LinearLight {
        ambient: Ambient::Flat(Vec3::new(0.3, 0.3, 0.4)),
        ..LinearLight::from_light(&trino_core::DEFAULT_LIGHT)
    };
    let draw = |tier: bool| {
        move |r: &mut PcRenderer| {
            r.set_camera(&Camera3 {
                eye: Vec3::new(0.0, 1.6, -5.0),
                target: Vec3::ZERO,
                ..Camera3::DEFAULT
            });
            r.set_linear_light(tier.then_some(&light));
            r.set_water(1.5, &[]);
            let turned = |x: f32, z: f32, yaw: f32| {
                Mat34::from_rotation_scale_translation(
                    Vec3::new(0.0, yaw, 0.0),
                    Vec3::new(1.4, 1.4, 1.4),
                    Vec3::new(x, 0.6, z),
                )
            };
            r.draw_model_matrix(
                BLOCK,
                &turned(0.2, 1.0, 0.4),
                Material::VertexLit,
                &ModelParams::DEFAULT,
            );
            let glass = ModelParams {
                tint: Color::rgba(255, 255, 255, 200),
                gloss: 150,
                ..ModelParams::DEFAULT
            };
            r.draw_model_matrix(BLOCK, &turned(-0.9, 0.0, 0.5), Material::VertexLit, &glass);
            let glow = ModelParams {
                blend: Blend::Add,
                ..glass
            };
            r.draw_model_matrix(BLOCK, &turned(0.9, 0.0, -0.4), Material::VertexLit, &glow);
            r.draw_billboard(PANEL, Vec3::new(0.0, 1.2, -0.5), &BillboardParams::DEFAULT);
            let water = ModelParams {
                water: Some(Water::DEFAULT),
                ..ModelParams::DEFAULT
            };
            let m = Mat34::from_rotation_scale_translation(
                Vec3::ZERO,
                Vec3::new(5.0, 1.0, 5.0),
                Vec3::new(0.0, 0.1, 0.0),
            );
            r.draw_model_matrix(POND, &m, Material::VertexLit, &water);
        }
    };
    for tier in [false, true] {
        for msaa in [false, true] {
            let way = Way { msaa, ..PLAIN };
            set_way(&mut f.r, way);
            let view = frame(&mut f, Some(LinearBlend::ALL), draw(tier));
            assert_eq!(f.r.frame_times().linear_blend_copies, 0);
            let old = frame(&mut f, None, draw(tier));
            assert!(far(&view, &old, 4) > 2000, "the blend shows");
            for (name, other) in [
                (
                    "copies",
                    Way {
                        copies: true,
                        ..way
                    },
                ),
                (
                    "CPU T&L",
                    Way {
                        hw_tnl: false,
                        ..way
                    },
                ),
            ] {
                set_way(&mut f.r, other);
                let b = frame(&mut f, Some(LinearBlend::ALL), draw(tier));
                // The oracle's share (ADR 0016): 0.5% of the pixels.
                let n = far(&view, &b, if name == "copies" { 1 } else { 8 });
                assert!(n * 200 <= (W * H) as usize, "{name}, {tier}, {msaa}: {n}");
            }
        }
    }
}

/// Pixels with a channel more than `by` apart.
fn far(a: &[u8], b: &[u8], by: u8) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > by))
        .count()
}

#[test]
fn off_is_the_old_frame_and_builds_nothing() {
    let _g = gpu();
    let Some(mut f) = fixture("off") else { return };
    f.r.upload_sprite(SpriteId(FILL), 4, 4, &[255; 64]);
    let font = f.font;
    let old = {
        f.r.begin_frame(BG);
        card(&mut f.r, font, H);
        f.r.end_frame();
        f.r.read_offscreen()
    };
    let built = f.r.pipeline_counts().render_thread;
    let calls = f.r.frame_times().draw_calls;
    for blend in [None, Some(LinearBlend::OFF)] {
        assert!(frame(&mut f, blend, |r| card(r, font, H)) == old);
        let t = f.r.frame_times();
        assert_eq!((t.linear_blend_passes, t.linear_blend_copies), (0, 0));
        assert_eq!(t.draw_calls, calls);
    }
    assert_eq!(f.r.pipeline_counts().render_thread, built, "no pipeline");
    assert_eq!(f.r.linear_blend_bytes(), None, "no target");
    // The view needs no target; the copies need one, of the picture's size.
    let on = frame(&mut f, Some(LinearBlend::ALL), |r| card(r, font, H));
    assert!(on != old);
    assert_eq!(f.r.linear_blend_bytes(), Some(0));
    f.r.set_linear_blend_copies(true);
    frame(&mut f, Some(LinearBlend::ALL), |r| card(r, font, H));
    assert_eq!(f.r.linear_blend_bytes(), Some(u64::from(W * H * 4)));
    assert!(frame(&mut f, None, |r| card(r, font, H)) == old);
}

/// `begin_frame` turns it off: a frame that never calls
/// `set_linear_blend` after one that did is the old frame.
#[test]
fn a_new_frame_starts_without_it() {
    let _g = gpu();
    let Some(mut f) = fixture("cleared") else {
        return;
    };
    f.r.upload_sprite(SpriteId(FILL), 4, 4, &[255; 64]);
    let font = f.font;
    for post in [false, true] {
        let silent = |r: &mut PcRenderer| {
            r.begin_frame(BG);
            r.set_post(post.then_some(&PostSettings::DEFAULT));
            card(r, font, H);
            r.end_frame();
            r.read_offscreen()
        };
        let old = silent(&mut f.r);
        let on = frame(&mut f, Some(LinearBlend::ALL), |r| {
            r.set_post(post.then_some(&PostSettings::DEFAULT));
            card(r, font, H);
        });
        assert!(on != old);
        assert!(silent(&mut f.r) == old, "post {post}");
        assert_eq!(f.r.frame_times().linear_blend_passes, 0);
    }
}

/// The console profiles have no such blender: the call changes nothing.
#[test]
fn the_console_profiles_ignore_it() {
    let _g = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        assert!(!r.caps().linear_blend);
        let mut shot = |blend: Option<&LinearBlend>| {
            r.begin_frame(BG);
            r.set_linear_blend(blend);
            r.fill_rect(Rect::new(10.0, 10.0, 40.0, 40.0), WARM);
            r.end_frame();
            r.read_offscreen()
        };
        assert!(shot(None) == shot(Some(&LinearBlend::ALL)), "{profile:?}");
        assert_eq!(r.linear_blend_bytes(), None);
    }
}

/// The core's reference is the same sum.
#[test]
fn the_reference_gives_the_hand_made_numbers() {
    let rgb = |c: Color| [c.r, c.g, c.b];
    assert_eq!(rgb(lit::over(BG, WARM)), OVER);
    assert_eq!(rgb(lit::add(BG, WARM)), ADDED);
}

/// What a full-screen panel costs at 1080p, by route: a measurement for
/// ADR 0068, not a gate. Blocks of the two frames alternate, so a drift
/// falls on both; the cost is the median of the paired differences.
///
/// ```sh
/// cargo test --release -p trino-platform-pc --test linear_blend -- \
///     --ignored --nocapture linear_blend_cost
/// ```
#[test]
#[ignore = "a measurement: run alone in release with --ignored --nocapture"]
fn linear_blend_cost_at_1080p() {
    let _g = gpu();
    const BLOCK_FRAMES: usize = 20;
    const PAIRS: usize = 15;
    // `TRINO_BENCH_SCALE=4`: 16 times the pixels, and the GPU's part (what
    // is waited for after the frame is submitted) divided back, so it
    // stands out of a busy machine's noise. The CPU's part is per frame at
    // any scale. An integrated GPU needs no scale (1, the default).
    let k: u32 = std::env::var("TRINO_BENCH_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let (w, h) = (1920 * k, 1080 * k);
    let median = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    // Renderers whose targets can and can't be viewed as sRGB. (The
    // variable is read when a renderer is made; this test runs alone.)
    let make = |copy: bool| -> Option<PcRenderer> {
        unsafe { std::env::set_var("TRINO_LINEAR_BLEND", if copy { "copy" } else { "" }) };
        let mut r = headless(SimProfile::Native)?;
        r.set_internal_size(w, h);
        Some(r)
    };
    let (Some(mut viewed), Some(mut plain)) = (make(false), make(true)) else {
        return;
    };
    #[derive(Clone, Copy, PartialEq)]
    enum Post {
        Off,
        On,
        /// With a shadow map, occlusion and an atmosphere over the scene.
        Effects,
    }
    // Milliseconds: the CPU's, then the GPU's after it.
    let draw = |r: &mut PcRenderer, blend: bool, panels: u32, post: Post| {
        let t = std::time::Instant::now();
        r.begin_frame(BG);
        r.set_camera(&camera(h as f32));
        if post != Post::Off {
            r.set_post(Some(&PostSettings {
                exposure: 0.5,
                ..PostSettings::DEFAULT
            }));
        }
        if post == Post::Effects {
            r.set_shadows(Some(&ShadowSettings::default()));
            r.set_ambient_occlusion(Some(&AmbientOcclusion::DEFAULT));
            r.set_atmosphere(Some(&Atmosphere::DUSK));
        }
        r.set_linear_blend(blend.then_some(&LinearBlend::ALL));
        for _ in 0..panels {
            r.fill_rect(Rect::new(0.0, 0.0, w as f32, h as f32), WARM);
        }
        // Under post, a 3D draw after them puts the panels in the HDR scene.
        let caster = ModelParams {
            shadow: ShadowCast::Mesh,
            ..UNLIT
        };
        r.draw_model_matrix(QUAD, &at(0.0, 0.0, 0.0), Material::VertexLit, &caster);
        r.end_frame();
        let cpu = t.elapsed().as_secs_f64() * 1000.0;
        r.wait_gpu();
        (cpu, t.elapsed().as_secs_f64() * 1000.0 - cpu)
    };
    // A frame's whole time at 1080p, and the CPU's part of it.
    let block = |r: &mut PcRenderer, blend, panels, post| {
        let (mut cpu, mut gpu) = (0.0, 0.0);
        for _ in 0..BLOCK_FRAMES {
            let (c, g) = draw(r, blend, panels, post);
            cpu += c / BLOCK_FRAMES as f64;
            gpu += g / (BLOCK_FRAMES as u32 * k * k) as f64;
        }
        (cpu + gpu, cpu)
    };
    let mut table = format!(
        "{}\n\n| MSAA | Post | Panels | encoded ms | view: added ms | copy: added ms | \
         of it CPU, view / copy | off frame, targets viewable: added ms | \
         extra MB, view / copy | copies a frame, view / copy |\n\
         |---|---|---|---|---|---|---|---|---|---|\n",
        viewed.adapter_info()
    );
    for r in [&mut viewed, &mut plain] {
        r.upload_mesh(QUAD, quad(WARM, false));
        // The first frame under it builds its pipelines.
        draw(r, false, 1, Post::Off);
        let t = std::time::Instant::now();
        draw(r, false, 1, Post::Off);
        let settled = t.elapsed();
        let t = std::time::Instant::now();
        draw(r, true, 1, Post::Off);
        println!(
            "first linear frame {:?} (a frame: {settled:?})",
            t.elapsed()
        );
    }
    for (msaa, post) in [
        (false, Post::Off),
        (true, Post::Off),
        (false, Post::On),
        (true, Post::On),
        (true, Post::Effects),
    ] {
        for panels in [1, 8] {
            for r in [&mut viewed, &mut plain] {
                r.set_msaa(msaa);
                block(r, false, panels, post);
                block(r, true, panels, post);
            }
            let copies = [&viewed, &plain].map(|r| r.frame_times().linear_blend_copies);
            let (mut base, mut view, mut copy, mut off) = (vec![], vec![], vec![], vec![]);
            let (mut view_cpu, mut copy_cpu) = (vec![], vec![]);
            for _ in 0..PAIRS {
                let a = block(&mut viewed, false, panels, post);
                let v = block(&mut viewed, true, panels, post);
                let b = block(&mut plain, false, panels, post);
                let c = block(&mut plain, true, panels, post);
                view.push(v.0 - a.0);
                view_cpu.push(v.1 - a.1);
                copy.push(c.0 - b.0);
                copy_cpu.push(c.1 - b.1);
                base.push(b.0);
                off.push(a.0 - b.0);
            }
            let mb =
                |r: &PcRenderer| r.linear_blend_bytes().unwrap_or(0) as f64 / 1e6 / (k * k) as f64;
            table += &format!(
                "| {} | {} | {panels} | {:.3} | {:+.3} | {:+.3} | {:+.3} / {:+.3} | {:+.3} | \
                 {:.1} / {:.1} | {} / {} |\n",
                if msaa { "4×" } else { "off" },
                match post {
                    Post::Off => "off",
                    Post::On => "on",
                    Post::Effects => "on, with effects",
                },
                median(&mut base),
                median(&mut view),
                median(&mut copy),
                median(&mut view_cpu),
                median(&mut copy_cpu),
                median(&mut off),
                mb(&viewed),
                mb(&plain),
                copies[0],
                copies[1],
            );
        }
    }
    println!("{table}");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/linear-blend");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("cost.md"), table).unwrap();
}
