//! The post stack's scene in 32 bits a pixel (`ScenePrecision::Bits32`,
//! issue #300, ADR 0090): the picture of the 64-bit one within the format's
//! step for every kind of draw and effect, half the bytes, and another way
//! for what keeps something in the scene's alpha, which 32 bits don't have.
//! Then what falls back to 64 bits, and that a change of precision, a
//! resize between two and a `precompile` build each format's passes once.

mod common;

use std::path::PathBuf;

use common::{headless, px, write_png};
use trino_core::lit::{LinearBlend, LinearLight};
use trino_core::{
    AmbientOcclusion, Atmosphere, Blend, Bloom, Camera3, Color, DynVertex, DynamicMesh, GlyphPose,
    Light, Mat34, Material, ModelId, ModelParams, PostSettings, PrecompileRequest, QualitySettings,
    Rect, Renderer, ScenePrecision, Shading, ShadowCast, ShadowPlane, ShadowSettings, ShadowTier,
    SpeedBlur, SpriteId, TextFx, TextOutline, TextParams, Tonemap, Vec2, Vec3, Water,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const W: u32 = 480;
const H: u32 = 270;
const SKY: Color = Color::rgb(96, 130, 170);
const FLOOR: ModelId = ModelId(0x3001);
const BOX: ModelId = ModelId(0x3002);
const CARD: ModelId = ModelId(0x3003);
const HOLES: SpriteId = SpriteId(0x3011);

const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);

const UNLIT: ModelParams = ModelParams {
    shading: Shading::Unlit,
    ..ModelParams::DEFAULT
};

/// One GPU test at a time in this binary (see `local_lights.rs`).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn blob(v: &[DynVertex], i: &[u16], uvs: bool) -> Vec<u8> {
    let mesh = DynamicMesh {
        uvs,
        ..DynamicMesh::new(v, i)
    };
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut b).unwrap();
    b
}

/// A square of `n` × `n` cells, one unit wide, facing `normal` (`up`: flat
/// on the ground, else toward the camera).
fn square(n: u16, up: bool, c: Color) -> Vec<u8> {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for b in 0..=n {
        for a in 0..=n {
            let (x, y) = (a as f32 / n as f32 - 0.5, b as f32 / n as f32 - 0.5);
            let (p, normal) = if up {
                (Vec3::new(x, 0.0, y), Vec3::new(0.0, 1.0, 0.0))
            } else {
                (Vec3::new(x, y, 0.0), Vec3::new(0.0, 0.0, -1.0))
            };
            v.push(DynVertex {
                uv: Vec2::new(x + 0.5, 0.5 - y),
                ..DynVertex::new(p, normal, c)
            });
            if a < n && b < n {
                let k = b * (n + 1) + a;
                i.extend([k, k + n + 1, k + 1, k + 1, k + n + 1, k + n + 2]);
            }
        }
    }
    blob(&v, &i, true)
}

fn cube(c: Color) -> Vec<u8> {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    let axes = [
        (X, Y, Vec3::new(0.0, 0.0, -1.0)),
        (Vec3::new(-1.0, 0.0, 0.0), Y, Vec3::new(0.0, 0.0, 1.0)),
        (Vec3::new(0.0, 0.0, 1.0), Y, X),
        (Vec3::new(0.0, 0.0, -1.0), Y, Vec3::new(-1.0, 0.0, 0.0)),
        (X, Vec3::new(0.0, 0.0, 1.0), Y),
    ];
    for (right, up, n) in axes {
        let k = v.len() as u16;
        for (a, b) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            v.push(DynVertex::new(right * a + up * b + n * 0.5, n, c));
        }
        i.extend([k, k + 2, k + 1, k, k + 3, k + 2]);
    }
    blob(&v, &i, false)
}

fn renderer(name: &str) -> Option<PcRenderer> {
    let mut r = headless(SimProfile::Native)?;
    r.set_internal_size(W, H);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-projects/scene-bits")
        .join(name);
    let assets = common::bake_project(&dir);
    common::upload(&assets, &mut r, None);
    r.upload_mesh(FLOOR, square(12, true, Color::rgb(170, 160, 140)));
    r.upload_mesh(BOX, cube(Color::rgb(200, 120, 70)));
    r.upload_mesh(CARD, square(1, false, Color::WHITE));
    let holes: Vec<u8> = (0..64)
        .flat_map(|i| [210, 220, 120, if i % 8 < 4 { 0 } else { 255 }])
        .collect();
    r.upload_sprite(HOLES, 8, 8, &holes);
    Some(r)
}

fn set_way(r: &mut PcRenderer, hw_tnl: bool, msaa: bool, scale: f32) {
    r.apply_quality(&QualitySettings {
        msaa: if msaa { 4 } else { 1 },
        render_scale: scale,
        sharpen: 0.0,
        ..QualitySettings::default()
    });
    r.set_hw_tnl(hw_tnl);
}

fn at(x: f32, y: f32, z: f32, s: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(
        Vec3::new(0.0, 0.5, 0.0),
        Vec3::new(s, s, s),
        Vec3::new(x, y, z),
    )
}

/// What a scene has besides its floor and boxes.
#[derive(Clone, Copy, Debug, Default)]
struct With {
    linear_scene: bool,
    linear_light: bool,
    shadows: Option<ShadowTier>,
    /// Translucent outlined texts under the 3D.
    texts: bool,
    /// Everything that blends, and the effects.
    all: bool,
}

const LINEAR: LinearBlend = LinearBlend {
    scene: true,
    ..LinearBlend::OFF
};

fn text(r: &mut PcRenderer, x: f32, y: f32, tint: Color, line: Color) {
    let p = TextParams {
        scale: 6.0,
        tint,
        ..TextParams::DEFAULT
    };
    let fx = TextFx {
        outline: Some(TextOutline {
            width: 2.0,
            color: line,
        }),
        ..TextFx::default()
    };
    r.draw_text_fx(common::font(), Vec2::new(x, y), "ABA", &p, &fx, &mut |_| {
        GlyphPose::default()
    });
}

fn draw(r: &mut PcRenderer, post: &PostSettings, clear: Color, w: With) -> Vec<u8> {
    let light = Light {
        dir: Vec3::new(0.4, -0.8, 0.45),
        ..trino_core::DEFAULT_LIGHT
    };
    r.begin_frame(clear);
    r.set_post(Some(post));
    r.set_linear_blend(w.linear_scene.then_some(&LINEAR));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 3.0, -5.0),
        target: Vec3::new(0.0, 0.3, 0.0),
        ..Camera3::DEFAULT
    });
    r.set_light(&light);
    r.set_linear_light(w.linear_light.then_some(&LinearLight::from_light(&light)));
    if let Some(tier_max) = w.shadows {
        r.set_shadows(Some(&ShadowSettings {
            tier_max,
            ..ShadowSettings::default()
        }));
        r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    }
    if w.all {
        r.set_ambient_occlusion(Some(&AmbientOcclusion::DEFAULT));
        let air = Atmosphere {
            shafts: 0.3,
            density: 0.01,
            ..Atmosphere::DUSK
        };
        r.set_atmosphere(Some(&air.with_sun(Vec3::new(0.1, 0.2, 1.0))));
        r.set_speed_blur(Some(&SpeedBlur {
            strength: 0.2,
            ..SpeedBlur::DEFAULT
        }));
        r.set_water(1.5, &[]);
    }
    if w.texts {
        // Under the 3D, one over the other, the second cut by a scissor.
        text(r, 20.0, 12.0, Color::rgba(255, 240, 200, 110), Color::BLACK);
        r.set_scissor(Some(Rect::new(0.0, 0.0, 92.0, H as f32)));
        text(
            r,
            34.0,
            26.0,
            Color::rgba(40, 220, 90, 150),
            Color::rgb(230, 30, 20),
        );
        r.set_scissor(None);
    }
    let cast = |shadow| ModelParams {
        shadow,
        ..ModelParams::DEFAULT
    };
    let floor =
        Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::new(9.0, 1.0, 9.0), Vec3::ZERO);
    r.draw_model_matrix(FLOOR, &floor, Material::VertexLit, &ModelParams::DEFAULT);
    let shadow = match w.shadows {
        Some(ShadowTier::Blob) => ShadowCast::Blob { radius: 0.9 },
        Some(_) => ShadowCast::Mesh,
        None => ShadowCast::None,
    };
    // Their shadows overlap.
    for (x, z) in [(-0.6, 0.2), (0.1, 0.5), (1.6, -0.6)] {
        let p = cast(shadow);
        r.draw_model_matrix(BOX, &at(x, 0.5, z, 0.9), Material::VertexLit, &p);
    }
    if w.all {
        let glass = ModelParams {
            tint: Color::rgba(120, 190, 255, 120),
            ..UNLIT
        };
        let kinds = [
            glass,
            ModelParams {
                blend: Blend::Add,
                ..glass
            },
            ModelParams {
                blend: Blend::Multiply,
                ..glass
            },
            ModelParams {
                texture: Some(HOLES),
                ..ModelParams::DEFAULT
            },
        ];
        for (k, p) in kinds.iter().enumerate() {
            let m = at(k as f32 * 1.2 - 1.8, 0.9, -1.4, 0.8);
            r.draw_model_matrix(CARD, &m, Material::VertexLit, p);
        }
        let pond = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(2.0, 1.0, 1.4),
            Vec3::new(-2.4, 0.06, -1.6),
        );
        let water = ModelParams {
            water: Some(Water::DEFAULT),
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(FLOOR, &pond, Material::VertexLit, &water);
    }
    r.fill_rect(
        Rect::new(10.0, 240.0, 80.0, 20.0),
        Color::rgba(255, 0, 0, 90),
    );
    r.end_frame();
    r.read_offscreen()
}

fn bits(precision: ScenePrecision, post: PostSettings) -> PostSettings {
    PostSettings { precision, ..post }
}

const NEUTRAL: PostSettings = PostSettings::DEFAULT;

/// (mean, worst, bytes past `by`) of two pictures.
fn differ(a: &[u8], b: &[u8], by: u8) -> (f32, u8, usize) {
    let d = || a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
    let mean = d().map(u32::from).sum::<u32>() as f32 / a.len() as f32;
    (
        mean,
        d().max().unwrap_or(0),
        d().filter(|d| *d > by).count(),
    )
}

fn evidence(name: &str, rgba: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/scene-bits");
    write_png(&dir.join(name), W, H, rgba);
}

/// Every kind of draw and every effect, on every way to the screen.
#[test]
fn both_precisions_draw_one_picture() {
    let _g = gpu();
    let Some(mut r) = renderer("all") else {
        return;
    };
    if !r.post_packed() {
        eprintln!("skipped: no 32-bit float targets");
        return;
    }
    let post = PostSettings {
        exposure: 1.1,
        tonemap: Tonemap::Reinhard,
        bloom: Some(Bloom {
            threshold: 0.4,
            ..Bloom::DEFAULT
        }),
        ..PostSettings::DEFAULT
    };
    for linear_scene in [false, true] {
        for (hw, msaa, scale) in [
            (true, false, 1.0),
            (false, false, 1.0),
            (true, true, 1.0),
            (true, true, 0.5),
        ] {
            for shadows in [ShadowTier::Planar, ShadowTier::Map] {
                set_way(&mut r, hw, msaa, scale);
                let w = With {
                    linear_scene,
                    linear_light: linear_scene,
                    shadows: Some(shadows),
                    texts: true,
                    all: true,
                };
                let what = format!("{w:?}, gpu {hw}, msaa {msaa}, scale {scale}");
                let wide = draw(&mut r, &bits(ScenePrecision::Bits64, post), SKY, w);
                let old = (r.scene_memory(), r.frame_times());
                let half = draw(&mut r, &bits(ScenePrecision::Bits32, post), SKY, w);
                let new = (r.scene_memory(), r.frame_times());
                let (mean, worst, far) = differ(&wide, &half, 6);
                println!("{what}: mean {mean:.2}, worst {worst}, {far} past 6");
                if hw && !msaa && shadows == ShadowTier::Planar {
                    evidence(&format!("wide_{linear_scene}.png"), &wide);
                    evidence(&format!("half_{linear_scene}.png"), &half);
                }
                // Truncated at each write; a step is wider in encoded values
                // than where the scene holds linear light.
                let most = if linear_scene { 1.5 } else { 2.5 };
                assert!(mean <= most, "{what}: mean {mean}");
                assert!(far <= half.len() / 1000, "{what}: {far} bytes past 6/255");
                // Half the bytes of each of them.
                let (o, n) = (old.0, new.0);
                assert_eq!(n.scene * 2, o.scene, "{what}");
                assert_eq!(n.msaa * 2, o.msaa, "{what}");
                assert_eq!(n.chain * 2, o.chain, "{what}");
                assert_eq!(n.second * 2, o.second, "{what}");
                assert_eq!((o.msaa > 0, o.scene > 0), (msaa, true), "{what}");
                // Two texts and a batch's planar shadows.
                let layers = 2 + (shadows == ShadowTier::Planar) as u32;
                assert_eq!(
                    (old.1.once_layers, new.1.once_layers),
                    (0, layers),
                    "{what}"
                );
            }
        }
    }
}

/// What lived in the alpha, by itself and strong: overlapping planar
/// shadows darken once, a text over another blends over it and keeps its
/// scissor.
#[test]
fn what_is_drawn_once_per_pixel_still_is() {
    let _g = gpu();
    let Some(mut r) = renderer("once") else {
        return;
    };
    if !r.post_packed() {
        return;
    }
    for linear_scene in [false, true] {
        for msaa in [false, true] {
            set_way(&mut r, true, msaa, 1.0);
            let bare = With {
                linear_scene,
                ..With::default()
            };
            for w in [
                With {
                    shadows: Some(ShadowTier::Planar),
                    ..bare
                },
                With {
                    texts: true,
                    ..bare
                },
            ] {
                let what = format!("{w:?}, msaa {msaa}");
                let without = draw(&mut r, &bits(ScenePrecision::Bits32, NEUTRAL), SKY, bare);
                assert_eq!(r.frame_times().once_layers, 0);
                let wide = draw(&mut r, &bits(ScenePrecision::Bits64, NEUTRAL), SKY, w);
                let half = draw(&mut r, &bits(ScenePrecision::Bits32, NEUTRAL), SKY, w);
                assert!(r.scene_memory().layer > 0, "{what}");
                let (mean, worst, _) = differ(&wide, &half, 0);
                let (_, _, shown) = differ(&without, &half, 24);
                println!("{what}: mean {mean:.2}, worst {worst}, {shown} bytes changed");
                if !msaa && !linear_scene {
                    let name = if w.texts { "texts" } else { "planar" };
                    evidence(&format!("{name}_wide.png"), &wide);
                    evidence(&format!("{name}_half.png"), &half);
                }
                assert!(shown > 1000, "{what}: it shows ({shown})");
                assert!(worst <= 6, "{what}: {worst}");
            }
        }
    }
}

/// An adapter that can't blend into the format, and a picture with an alpha
/// of its own: the 64-bit frame, byte for byte.
#[test]
fn it_falls_back_to_64_bits() {
    let _g = gpu();
    let Some(mut r) = renderer("fallback") else {
        return;
    };
    let w = With {
        shadows: Some(ShadowTier::Planar),
        texts: true,
        ..With::default()
    };
    set_way(&mut r, true, false, 1.0);
    let clear = Color::rgba(40, 60, 90, 128);
    for clear in [clear, SKY] {
        if clear == SKY {
            r.disable_packed_targets();
            assert!(!r.post_packed());
        }
        let wide = draw(&mut r, &bits(ScenePrecision::Bits64, NEUTRAL), clear, w);
        let memory = r.scene_memory();
        let half = draw(&mut r, &bits(ScenePrecision::Bits32, NEUTRAL), clear, w);
        assert!(wide == half, "{clear:?}: another picture");
        assert_eq!(memory, r.scene_memory());
        assert_eq!(memory.scene, u64::from(W * H) * 8);
        assert_eq!(r.frame_times().once_layers, 0);
        assert_eq!(px(&half, W, 470, 4)[3], clear.a, "the sky keeps its alpha");
    }
}

/// Frames that go back and forth build each format's passes once, and a
/// size changed under one is right under the other.
#[test]
fn a_change_of_precision_builds_nothing_twice() {
    let _g = gpu();
    let (Some(mut r), Some(mut fresh)) = (renderer("turns"), renderer("turns-fresh")) else {
        return;
    };
    if !r.post_packed() {
        return;
    }
    let w = With {
        linear_scene: true,
        linear_light: true,
        shadows: Some(ShadowTier::Map),
        texts: true,
        all: true,
    };
    use ScenePrecision::{Bits32, Bits64};
    let [wide, half] = [Bits64, Bits32].map(|p| bits(p, NEUTRAL));
    for r in [&mut r, &mut fresh] {
        set_way(r, true, true, 1.0);
    }
    draw(&mut r, &wide, SKY, w);
    draw(&mut r, &half, SKY, w);
    assert!(r.frame_times().pipelines > 0, "the other format's passes");
    for (round, scale) in [1.0, 0.5, 1.0].into_iter().enumerate() {
        for r in [&mut r, &mut fresh] {
            set_way(r, true, true, scale);
        }
        for post in [&wide, &half, &half, &wide] {
            let got = draw(&mut r, post, SKY, w);
            let built = r.frame_times().pipelines;
            assert_eq!(built, 0, "round {round}, {:?}", post.precision);
            // Against a renderer that only ever drew in this one.
            if post.precision == Bits32 {
                let want = draw(&mut fresh, post, SKY, w);
                assert!(want == got, "round {round}: {:?}", differ(&want, &got, 0));
            }
        }
    }
}

/// `precompile` builds one format's passes: as many as ever without a word,
/// the 32-bit ones in their place for who asks, and none left for a frame.
#[test]
fn precompile_builds_the_format_asked_for() {
    let _g = gpu();
    if !headless(SimProfile::Native).is_some_and(|r| r.post_packed()) {
        return;
    }
    let base = PrecompileRequest::EVERYTHING.blocking();
    assert_eq!(base.precision, ScenePrecision::Bits64);
    let w = With {
        shadows: Some(ShadowTier::Planar),
        texts: true,
        all: true,
        ..With::default()
    };
    let mut counts = Vec::new();
    for asked in [ScenePrecision::Bits64, ScenePrecision::Bits32] {
        for drawn in [ScenePrecision::Bits64, ScenePrecision::Bits32] {
            let Some(mut r) = renderer("warm") else {
                return;
            };
            set_way(&mut r, true, true, 1.0);
            let status = r.precompile(&base.with_precision(asked));
            assert!(status.is_done());
            // (The GPU T&L's twins come once it is built.)
            r.precompile(&base.with_precision(asked));
            let built = r.pipeline_counts().precompiled;
            if drawn == asked {
                counts.push((status.total, built));
            }
            let before = r.pipeline_counts().render_thread;
            draw(&mut r, &bits(drawn, NEUTRAL), SKY, w);
            let late = r.pipeline_counts().render_thread - before;
            println!("asked {asked:?}, drawn {drawn:?}: {built} ahead, {late} late");
            assert_eq!(late == 0, asked == drawn, "{asked:?} for {drawn:?}: {late}");
        }
    }
    // The same jobs; the layers' five pipelines for each sample count.
    let [(jobs, wide), (jobs32, half)] = counts[..] else {
        panic!("{counts:?}");
    };
    assert_eq!((jobs, wide + 10), (jobs32, half));
}

#[test]
fn the_default_is_64_bits() {
    assert_eq!(PostSettings::DEFAULT.precision, ScenePrecision::Bits64);
    assert_eq!(PostSettings::FILMIC.precision, ScenePrecision::Bits64);
}
