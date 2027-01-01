//! A change of level of detail on the PC's renderer (issue #376, ADR 0132):
//! the two levels share the pixels out as `LodFade::has` says, on both T&L
//! paths and in every light a frame can have, and their shadows with them;
//! what blends fades by its opacity; and a frame that asks for none is the
//! frame it was. GPU-gated like the goldens.

use trino_asset_pipeline::primitive::{Pivot, Primitive, Shape};
use trino_core::lit::LinearLight;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    BillboardParams, Color, HullOutline, Instance, LightShadow, LocalLight, LodFade, Mat34,
    Material, ModelId, ModelParams, PostSettings, Ramp, Renderer, Shading, ShadowCast,
    ShadowSettings, SpriteId, Surface, SurfaceMaps, TexFilter, ToonSurface, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const FINE: ModelId = ModelId(1);
const COARSE: ModelId = ModelId(2);
const FLOOR: ModelId = ModelId(3);
/// The fine ball's own mesh again: another level that looks the same.
const TWIN: ModelId = ModelId(4);
/// Opaque stripes.
const STRIPES: SpriteId = SpriteId(9);
/// A mask: half its texels are holes.
const MASK: SpriteId = SpriteId(10);
/// Alpha in soft steps.
const SOFT: SpriteId = SpriteId(11);
/// The models' own, under the looks without a texture.
const WHITE: SpriteId = SpriteId(12);
/// A normal map that leans one way and the other.
const LEAN: SpriteId = SpriteId(13);

const BACK: Color = Color::rgb(200, 150, 100);
const W: u32 = 320;
const H: u32 = 240;
const AMOUNTS: [u8; 7] = [0, 9, 40, 100, 128, 200, 255];

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn prim(shape: Shape, color: [u8; 4], segments: u32) -> Vec<u8> {
    let p = Primitive {
        shape,
        color,
        pivot: Pivot::Center,
        segments,
        ..Primitive::default()
    };
    let mut data = p.build();
    // (Seen from the camera's side; without them no texture would be drawn.)
    data.uvs = data.positions.iter().map(|p| [p[0], p[1]]).collect();
    data.texture = Some(WHITE.0);
    data.encode().unwrap()
}

fn renderer() -> Option<PcRenderer> {
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return None;
        }
    };
    r.set_internal_size(W, H);
    let ball = |n, color| prim(Shape::Sphere { radius: 1.2 }, color, n);
    r.upload_mesh(FINE, ball(24, [220, 120, 80, 255]));
    r.upload_mesh(TWIN, ball(24, [220, 120, 80, 255]));
    r.upload_mesh(COARSE, ball(6, [90, 140, 220, 255]));
    let floor = Shape::Plane { size: [14.0, 14.0] };
    r.upload_mesh(FLOOR, prim(floor, [214, 202, 172, 255], 1));
    let texels = |f: fn(u32) -> [u8; 4]| (0..64).flat_map(f).collect::<Vec<u8>>();
    r.upload_sprite(WHITE, 8, 8, &[255; 256]);
    r.upload_sprite(
        STRIPES,
        8,
        8,
        &texels(|k| [if k % 4 < 2 { 250 } else { 120 }, 220, 200, 255]),
    );
    r.upload_sprite(
        MASK,
        8,
        8,
        &texels(|k| [250, 220, 40, if k % 8 < 4 { 255 } else { 0 }]),
    );
    r.upload_sprite(
        SOFT,
        8,
        8,
        &texels(|k| [240, 240, 255, 60 + (k % 8) as u8 * 20]),
    );
    r.upload_sprite(
        LEAN,
        8,
        8,
        &texels(|k| [if k % 4 < 2 { 60 } else { 196 }, 128, 230, 255]),
    );
    Some(r)
}

fn at(x: f32, y: f32, z: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(x, y, z))
}

fn camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 2.2, -5.0),
        target: Vec3::new(0.0, 0.9, 0.0),
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

/// What lights a frame: per vertex, per pixel by a lamp, in linear light, and
/// there by a lamp whose shadow has a map.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lit {
    Sun,
    Lamp,
    Linear,
    Marked,
}

const LITS: [Lit; 4] = [Lit::Sun, Lit::Lamp, Lit::Linear, Lit::Marked];

const LAMP: LocalLight =
    LocalLight::point(Vec3::new(-2.0, 3.2, -2.2), Color::rgb(255, 190, 110), 11.0);

fn light(r: &mut PcRenderer, lit: Lit) {
    r.set_light(&DEFAULT_LIGHT);
    if matches!(lit, Lit::Linear | Lit::Marked) {
        r.set_linear_light(Some(&LinearLight::from_light(&DEFAULT_LIGHT)));
    }
    if matches!(lit, Lit::Lamp | Lit::Marked) {
        r.set_local_lights(&[LAMP]);
    }
    if lit == Lit::Marked {
        r.set_light_shadows(&[LightShadow::of(&LAMP)]);
    }
}

/// What a level is drawn with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Plain,
    Textured,
    /// Cut by the game at an alpha of its own.
    Cut,
    /// A mask nobody asked a cutoff for.
    Mask,
    Toon,
    /// Maps over its texture (issue #365): pipelines of their own.
    Maps,
}

/// No copy, and a shadow of its mesh.
const ALONE: (bool, ShadowCast) = (false, ShadowCast::Mesh);

const LOOKS: [Look; 6] = [
    Look::Plain,
    Look::Textured,
    Look::Cut,
    Look::Mask,
    Look::Toon,
    Look::Maps,
];

fn params(r: &mut PcRenderer, look: Look) -> ModelParams {
    let base = ModelParams {
        shadow: ShadowCast::Mesh,
        filter: TexFilter::Point,
        ..ModelParams::DEFAULT
    };
    let textured = |t| ModelParams {
        texture: Some(t),
        ..base
    };
    match look {
        Look::Plain => base,
        Look::Textured => textured(STRIPES),
        Look::Cut => textured(SOFT),
        Look::Mask => textured(MASK),
        Look::Toon => ToonSurface::with_ramp(Ramp::DEFAULT).over(r, &base),
        Look::Maps => {
            let maps = SurfaceMaps {
                normal: LEAN,
                ..SurfaceMaps::NONE
            };
            let surface = Surface {
                maps,
                ..Surface::NONE
            };
            surface.over(r, &textured(STRIPES))
        }
    }
}

/// A draw of `model` under `fade`: as a copy or alone, and its shadow.
fn level(
    r: &mut PcRenderer,
    (model, look): (ModelId, Look),
    fade: Option<LodFade>,
    (copy, shadow): (bool, ShadowCast),
) {
    let p = ModelParams {
        shadow,
        ..params(r, look)
    };
    assert!(r.set_lod_fade(fade));
    if look == Look::Cut {
        r.set_alpha_cutoff(Some(0.5));
    }
    let m = at(0.0, 1.3, 0.0);
    if copy {
        r.draw_model_instances(model, &[Instance::new(m)], &p);
    } else {
        r.draw_model_matrix(model, &m, Material::VertexLit, &p);
    }
    r.set_alpha_cutoff(None);
    r.set_lod_fade(None);
}

fn frame(r: &mut PcRenderer, lit: Lit, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    r.begin_frame(BACK);
    r.set_camera(&camera());
    light(r, lit);
    draw(r);
    r.end_frame();
    r.read_offscreen()
}

/// The pixels where `a` and `b` are not the same, and by how much at most.
fn differ(a: &[u8], b: &[u8]) -> (usize, u8) {
    let mut n = 0;
    let mut most = 0;
    for (p, q) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        let d = p.iter().zip(q).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
        n += (d > 0) as usize;
        most = most.max(d);
    }
    (n, most)
}

/// The mean difference of a channel, in 1/255.
fn mean(a: &[u8], b: &[u8]) -> f64 {
    let sum: u64 = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f64 / (a.len() / 4 * 3) as f64
}

/// Each pixel is one level's, the one `LodFade::has` says, whatever the
/// surface, the light and the way it is drawn: never both, never neither.
///
/// (The two balls are 15 cm apart in places, so in a shadow map one would
/// stand in the other's light: the floor alone casts here.)
#[test]
fn the_levels_share_the_pixels_out_on_every_path() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for lit in LITS {
            let scene = |r: &mut PcRenderer, draws: &[(ModelId, Option<LodFade>)], look, copy| {
                frame(r, lit, |r| {
                    let cast = ModelParams {
                        shadow: ShadowCast::Mesh,
                        ..ModelParams::DEFAULT
                    };
                    r.draw_model_matrix(FLOOR, &at(0.0, 0.0, 0.0), Material::VertexLit, &cast);
                    for (model, fade) in draws {
                        level(r, (*model, look), *fade, (copy, ShadowCast::None));
                    }
                })
            };
            for look in LOOKS {
                // (A mask off the GPU path blends out of a change, as ever.)
                if look == Look::Mask && !hw {
                    continue;
                }
                let whole = [FINE, COARSE].map(|m| scene(&mut r, &[(m, None)], look, false));
                if look != Look::Plain {
                    let plain = scene(&mut r, &[(FINE, None)], Look::Plain, false);
                    assert!(differ(&whole[0], &plain).0 > 500, "{look:?}: it is seen");
                }
                let (apart, _) = differ(&whole[0], &whole[1]);
                assert!(apart > 2000, "{look:?}: the two levels are two pictures");
                for amount in AMOUNTS {
                    for copy in [false, true] {
                        let what = format!("{look:?}, {lit:?}, hw {hw}, {amount}, copy {copy}");
                        let [out, come] = [true, false].map(|out| LodFade { amount, out });
                        let both = [(FINE, Some(out)), (COARSE, Some(come))];
                        let img = scene(&mut r, &both, look, copy);
                        let mut mixed = Vec::new();
                        for k in 0..W * H {
                            let from = come.has(k % W, k / W) as usize;
                            let i = k as usize * 4;
                            mixed.extend_from_slice(&whole[from][i..i + 4]);
                        }
                        assert_eq!(differ(&img, &mixed), (0, 0), "{what}");
                    }
                }
            }
        }
    }
}

const SHADOWS: ShadowSettings = ShadowSettings {
    distance: 14.0,
    ..ShadowSettings::DEFAULT
};

/// Two levels that look the same: at every moment of the change the picture is
/// the one without it, the shadow on the floor too, in the sun's map and in a
/// lamp's.
#[test]
fn a_change_between_equal_levels_shows_nothing() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let floor = |r: &mut PcRenderer| {
        r.set_shadows(Some(&SHADOWS));
        let plain = ModelParams::DEFAULT;
        r.draw_model_matrix(FLOOR, &at(0.0, 0.0, 0.0), Material::VertexLit, &plain);
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for lit in LITS {
            for look in LOOKS {
                if look == Look::Mask && !hw {
                    continue;
                }
                let bare = frame(&mut r, lit, |r| {
                    floor(r);
                    let p = ModelParams {
                        shadow: ShadowCast::None,
                        ..params(r, look)
                    };
                    r.draw_model_matrix(FINE, &at(0.0, 1.3, 0.0), Material::VertexLit, &p);
                });
                let want = frame(&mut r, lit, |r| {
                    floor(r);
                    level(r, (FINE, look), None, ALONE);
                });
                assert!(differ(&bare, &want).0 > 300, "{look:?}, {lit:?}: a shadow");
                for amount in AMOUNTS {
                    let img = frame(&mut r, lit, |r| {
                        floor(r);
                        level(r, (FINE, look), Some(LodFade { amount, out: true }), ALONE);
                        level(r, (TWIN, look), Some(LodFade { amount, out: false }), ALONE);
                    });
                    let what = format!("{look:?}, {lit:?}, hw {hw}, {amount}");
                    assert_eq!(differ(&img, &want), (0, 0), "{what}");
                }
            }
        }
    }
}

/// A change takes fifteen frames at 60 a second, and none of them moves the
/// picture by much: against the hard switch, which moves it all at once.
#[test]
fn a_crossing_has_no_jump() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let outline = ToonSurface::with_outline(HullOutline {
        px: 3.0,
        ..HullOutline::DEFAULT
    });
    for (what, tint, lined) in [
        ("solid", Color::WHITE, false),
        ("glass", Color::rgba(255, 255, 255, 140), false),
        ("outlined", Color::WHITE, true),
    ] {
        let draw = |r: &mut PcRenderer, model, fade: Option<LodFade>| {
            let base = ModelParams {
                shadow: ShadowCast::Mesh,
                ..ModelParams::tinted(tint)
            };
            let p = if lined { outline.over(r, &base) } else { base };
            r.set_lod_fade(fade);
            r.draw_model_matrix(model, &at(0.0, 1.3, 0.0), Material::VertexLit, &p);
            r.set_lod_fade(None);
        };
        let scene = |r: &mut PcRenderer, n: u32| {
            frame(r, Lit::Linear, |r| {
                r.set_shadows(Some(&SHADOWS));
                let plain = ModelParams::DEFAULT;
                r.draw_model_matrix(FLOOR, &at(0.0, 0.0, 0.0), Material::VertexLit, &plain);
                if n == 0 {
                    return draw(r, FINE, None);
                }
                if n >= 15 {
                    return draw(r, COARSE, None);
                }
                let amount = (n * 255 / 15) as u8;
                draw(r, FINE, Some(LodFade { amount, out: true }));
                draw(r, COARSE, Some(LodFade { amount, out: false }));
            })
        };
        let frames: Vec<_> = (0..=15).map(|n| scene(&mut r, n)).collect();
        let hard = mean(&frames[0], &frames[15]);
        let steps = frames.windows(2).map(|w| mean(&w[0], &w[1]));
        let most = steps.fold(0.0, f64::max);
        println!(
            "{what}: a hard switch moves the frame by {hard:.3}/255, a frame of the change by {most:.3} at most"
        );
        // (An outline's hull can't be shared out: it changes at the middle.)
        let share = if lined { 0.35 } else { 0.2 };
        assert!(
            most <= hard * share,
            "{what}: {most:.3}/255 in a frame, a hard switch {hard:.3}"
        );
    }
}

/// A texture or a tint that blends has no pixels to give away: each level's
/// opacity is its share, the same in every pixel.
#[test]
fn what_blends_fades_by_its_opacity() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let unlit = |tint, texture| ModelParams {
        shading: Shading::Unlit,
        texture,
        ..ModelParams::tinted(tint)
    };
    const GLASS: Color = Color::rgba(255, 255, 255, 120);
    let cases = [
        ("glass", unlit(GLASS, None), Look::Plain),
        (
            "a soft texture",
            unlit(Color::WHITE, Some(SOFT)),
            Look::Plain,
        ),
        // (Lit, its maps given in the frame: pipelines of their own.)
        ("glass with maps", ModelParams::tinted(GLASS), Look::Maps),
    ];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for ((what, p, look), copy) in cases.iter().flat_map(|c| [(*c, false), (*c, true)]) {
            let what = format!("{what}, copy {copy}");
            let mut shot_with = |fade, maps: bool| {
                frame(&mut r, Lit::Sun, |r| {
                    let mut p = match look {
                        Look::Maps => ModelParams {
                            tint: p.tint,
                            shadow: ShadowCast::None,
                            ..params(r, look)
                        },
                        _ => p,
                    };
                    if !maps {
                        p.layers = ModelParams::DEFAULT.layers;
                    }
                    let m = at(0.0, 1.3, 0.0);
                    r.set_lod_fade(fade);
                    if copy {
                        r.draw_model_instances(FINE, &[Instance::new(m)], &p);
                    } else {
                        r.draw_model_matrix(FINE, &m, Material::VertexLit, &p);
                    }
                })
            };
            let whole = shot_with(None, true);
            if look == Look::Maps {
                // (The same glass with its texture alone.)
                let bare = shot_with(None, false);
                assert!(differ(&whole, &bare).0 > 1000, "{what}: its maps show");
            }
            let mut shot = |fade| shot_with(fade, true);
            let back = [BACK.r, BACK.g, BACK.b, 255];
            let empty: Vec<u8> = (0..W * H).flat_map(|_| back).collect();
            assert!(differ(&whole, &empty).0 > 5000, "{what}: it is there");
            let mut tones: Vec<_> = whole.as_chunks::<4>().0.to_vec();
            tones.sort_unstable();
            tones.dedup();
            // (Unlit, so more tones than the ground's and its own are the texture's.)
            assert!(p.texture.is_none() || tones.len() > 5, "{what}: it is seen");
            for (amount, out) in AMOUNTS.into_iter().flat_map(|a| [(a, true), (a, false)]) {
                let img = shot(Some(LodFade { amount, out }));
                // (Of sixteen, as the pixels of what does not blend.)
                let n = (i32::from(amount) + 7) / 16;
                let own = if out { 16 - n } else { n };
                let want = whole.iter().zip(&empty).map(|(w, b)| {
                    let (w, b) = (i32::from(*w), i32::from(*b));
                    ((w * own + b * (16 - own)) as f32 / 16.0).round() as u8
                });
                let want: Vec<u8> = want.collect();
                // (A few pixels of the outline are another T&L path's, which
                // the faded draw may take; a pattern would be hundreds.)
                let pairs = img.as_chunks::<4>().0.iter().zip(want.as_chunks::<4>().0);
                let far = pairs.filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 2));
                let far = far.count();
                println!("{what}, hw {hw}, {amount}, out {out}: {far} pixels");
                assert!(far <= 40, "{what}, hw {hw}, {amount}, out {out}: {far}");
            }
        }
    }
}

/// An impostor at the end of a chain shares its pixels out like a mesh.
#[test]
fn a_billboard_shares_its_pixels_out() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let p = BillboardParams {
        size: Vec2::new(2.0, 2.0),
        ..BillboardParams::DEFAULT
    };
    let card = |r: &mut PcRenderer, fade| {
        frame(r, Lit::Sun, |r| {
            r.set_lod_fade(fade);
            r.draw_billboard(MASK, Vec3::new(0.0, 1.3, 0.0), &p);
        })
    };
    let whole = card(&mut r, None);
    let none = frame(&mut r, Lit::Sun, |_| {});
    for amount in AMOUNTS {
        for out in [false, true] {
            let fade = LodFade { amount, out };
            let img = card(&mut r, Some(fade));
            let mut want = Vec::new();
            for k in 0..W * H {
                let from = if fade.has(k % W, k / W) {
                    &whole
                } else {
                    &none
                };
                want.extend_from_slice(&from[k as usize * 4..][..4]);
            }
            assert_eq!(differ(&img, &want), (0, 0), "{fade:?}");
        }
    }
}

/// Under the post stack and with four samples a pixel the two levels still add
/// up to one.
#[test]
fn the_change_holds_under_msaa_and_the_post_stack() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    for msaa in [false, true] {
        r.set_msaa(msaa);
        for post in [false, true] {
            let mut shot = |look, fade: Option<u8>| {
                frame(&mut r, Lit::Linear, |r| {
                    if post {
                        r.set_post(Some(&PostSettings::DEFAULT));
                    }
                    match fade {
                        None => level(r, (FINE, look), None, ALONE),
                        Some(amount) => {
                            let f = |out| Some(LodFade { amount, out });
                            level(r, (FINE, look), f(true), ALONE);
                            level(r, (TWIN, look), f(false), ALONE);
                        }
                    }
                })
            };
            // (A surface with maps has pipelines of its own for each.)
            let wants = [Look::Textured, Look::Plain, Look::Maps].map(|l| (l, shot(l, None)));
            let (_, seen) = &wants[2];
            assert!(differ(seen, &wants[0].1).0 > 500, "the maps are seen");
            for (look, want) in &wants[1..] {
                for amount in AMOUNTS {
                    let img = shot(*look, Some(amount));
                    let what = format!("{look:?}, msaa {msaa}, post {post}, {amount}");
                    assert_eq!(differ(&img, want), (0, 0), "{what}");
                }
            }
        }
    }
}

/// Without a change of detail nothing is built or drawn for it; a console
/// profile switches hard; and the state ends with the frame.
#[test]
fn a_frame_without_a_change_is_the_frame_it_was() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let whole = |r: &mut PcRenderer| {
        frame(r, Lit::Sun, |r| {
            let p = ModelParams::DEFAULT;
            r.draw_model_matrix(FINE, &at(0.0, 1.3, 0.0), Material::VertexLit, &p);
        })
    };
    let want = whole(&mut r);
    whole(&mut r);
    assert_eq!(r.frame_times().pipelines, 0, "all it needs is built");
    frame(&mut r, Lit::Sun, |r| {
        r.set_lod_fade(Some(LodFade {
            amount: 120,
            out: false,
        }));
    });
    assert_eq!(
        differ(&whole(&mut r), &want),
        (0, 0),
        "cleared by the next frame"
    );
    assert_eq!(r.frame_times().pipelines, 0, "and nothing for a change");
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Ok(mut r) = pollster::block_on(PcRenderer::new_headless(profile)) else {
            return;
        };
        r.begin_frame(BACK);
        assert!(!r.set_lod_fade(Some(LodFade {
            amount: 120,
            out: true
        })));
        r.end_frame();
    }
}

/// The picture's own lines and lens decide where a level starts.
#[test]
fn the_view_follows_the_picture_and_the_preset() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    // (The core's sine is a thousandth off, more of a small angle's.)
    let close = |a: f32, b: f32| (a - b).abs() < 1e-2 * b;
    r.set_internal_size(1920, 1080);
    r.begin_frame(BACK);
    r.set_camera(&camera());
    assert!(close(r.lod_view(), 1.0), "{}", r.lod_view());
    r.set_internal_size(1280, 540);
    assert!(close(r.lod_view(), 0.5), "{}", r.lod_view());
    r.set_render_scale(0.5);
    assert!(close(r.lod_view(), 0.25), "{}", r.lod_view());
    r.set_camera(&Camera3 {
        fov_y: 2.0 * (0.5f32 * 30f32.to_radians().tan()).atan(),
        ..camera()
    });
    assert!(
        close(r.lod_view(), 0.5),
        "a lens twice as long: {}",
        r.lod_view()
    );
    r.end_frame();
}
