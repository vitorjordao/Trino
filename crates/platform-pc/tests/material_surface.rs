//! Emissive strength and metal (issue #186, ADR 0065) on the PC renderer.
//! A card's pixel is held to the core's reference (`trino_core::surface`)
//! read past white through a dark exposure: the emissive times its strength
//! after the texture and before the fog, the metal's diffuse and highlight
//! for the global light and for a local one. A strength of 4 lights a bloom
//! whose threshold is 1.0, which a white emissive leaves dark. Both T&L
//! paths draw the same picture for every kind of draw, per submesh and per
//! instanced copy too, and the console profiles draw byte for byte the frame
//! they drew without the two fields. Evidence PNGs in
//! `target/evidence/material-surface`. GPU-gated like the goldens.

use std::path::{Path, PathBuf};

use trino_core::layers::{LayerBlend, SurfaceLayer, SurfaceLayers};
use trino_core::lit::{Ambient, LinearLight};
use trino_core::post::{Bloom, tone};
use trino_core::render3d::{Camera3, Light};
use trino_core::water::Water;
use trino_core::{
    Blend, Color, DynVertex, DynamicMesh, EmissiveStrength, Fog, Instance, LocalLight, Mat34,
    Material, ModelId, ModelParams, PostSettings, Renderer, Shading, SpriteId, SubmeshSurface,
    Vec2, Vec3, surface,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const CARD: ModelId = ModelId(0x1861);
const BALL: ModelId = ModelId(0x1862);
const SHEET: ModelId = ModelId(0x1863);
const PAIR: ModelId = ModelId(0x1864);
/// The card and the ball with UVs (a mesh without them draws untextured).
const CARD_UV: ModelId = ModelId(0x1868);
const BALL_UV: ModelId = ModelId(0x1869);
const TINTED: SpriteId = SpriteId(0x1865);
const CONTROL: SpriteId = SpriteId(0x1866);
const RAMP: SpriteId = SpriteId(0x1867);
/// The texture's one color.
const TEXEL: [u8; 3] = [255, 160, 80];
const VERTEX: Color = Color::rgb(200, 120, 90);
const W: u32 = 320;
const H: u32 = 180;

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            if profile == SimProfile::Native {
                r.set_internal_size(W, H);
            }
            r.set_hw_tnl(true);
            upload(&mut r);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn evidence(name: &str, w: u32, h: u32, rgba: &[u8]) {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/evidence/material-surface")
        .join(format!("{name}.png"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// A `cells` × `cells` grid of `side` meters facing the camera (−z), its
/// normals bent outward by `bulge`.
fn grid(side: f32, cells: u16, bulge: f32, color: Color, uv: bool) -> Vec<u8> {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for y in 0..=cells {
        for x in 0..=cells {
            let (u, w) = (x as f32 / cells as f32, y as f32 / cells as f32);
            let p = Vec3::new((u - 0.5) * side, (w - 0.5) * side, 0.0);
            let n = Vec3::new(p.x * bulge, p.y * bulge, -1.0).normalized();
            v.push(DynVertex {
                uv: Vec2::new(u, w),
                ..DynVertex::new(p, n, color)
            });
        }
    }
    for y in 0..cells {
        for x in 0..cells {
            let a = y * (cells + 1) + x;
            let (b, c) = (a + 1, a + cells + 1);
            i.extend_from_slice(&[a, c + 1, b, a, c, c + 1]);
        }
    }
    let mesh = DynamicMesh::new(&v, &i);
    let mesh = if uv { mesh.textured(TINTED) } else { mesh };
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut b), Ok(b.len()));
    b
}

fn upload(r: &mut PcRenderer) {
    r.upload_mesh(CARD, grid(2.0, 2, 0.0, VERTEX, false));
    r.upload_mesh(BALL, grid(1.0, 8, 1.2, VERTEX, false));
    r.upload_mesh(
        SHEET,
        grid(3.0, 12, 0.0, Color::rgba(60, 120, 200, 160), false),
    );
    r.upload_mesh(CARD_UV, grid(2.0, 2, 0.0, VERTEX, true));
    r.upload_mesh(BALL_UV, grid(1.0, 8, 1.2, VERTEX, true));
    // The ball's grid as two submeshes, half the triangles each.
    let mut pair = grid(1.0, 8, 1.2, VERTEX, false);
    let (all, half) = (8 * 8 * 6u32, 8 * 8 * 3u32);
    pair.extend_from_slice(b"SUBM");
    let mut body = 2u32.to_le_bytes().to_vec();
    for (first, count, material) in [(0, half, 0), (half, all - half, 1)] {
        for word in [first, count, 0, material, 1] {
            body.extend_from_slice(&word.to_le_bytes());
        }
        for f in [0.0f32, 0.0, 0.0, 1.0] {
            body.extend_from_slice(&f.to_le_bytes());
        }
    }
    pair.extend_from_slice(&(body.len() as u32).to_le_bytes());
    pair.extend_from_slice(&body);
    r.upload_mesh(PAIR, pair);
    let flat = |c: [u8; 4]| (0..64).flat_map(|_| c).collect::<Vec<u8>>();
    let [tr, tg, tb] = TEXEL;
    r.upload_sprite(TINTED, 8, 8, &flat([tr, tg, tb, 255]));
    r.upload_sprite(CONTROL, 8, 8, &flat([255, 0, 0, 0]));
    let ramp: Vec<u8> = (0..64u32)
        .flat_map(|i| [170, 170, 170, (i % 8 * 36) as u8])
        .collect();
    r.upload_sprite(RAMP, 8, 8, &ramp);
}

/// Straight on: at the frame's center the card's normal, the way to the
/// eye and the way to the light are one direction.
const SUN: Light = Light {
    dir: Vec3::new(0.0, 0.0, 1.0),
    ambient: 0.25,
    color: Color::WHITE,
    ambient_color: Color::WHITE,
    fog: Fog::NONE,
    ..Light::DEFAULT
};

/// Two stops and more under: 1.0 of the frame reads well below white, so a
/// pixel shows how far past it the target held.
const DARK: PostSettings = PostSettings {
    exposure: 0.05,
    ..PostSettings::DEFAULT
};

fn at(x: f32, y: f32, z: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0), Vec3::new(x, y, z))
}

fn begin(r: &mut PcRenderer, light: &Light, post: Option<&PostSettings>) {
    r.begin_frame(Color::BLACK);
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -3.0),
        target: Vec3::ZERO,
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(light);
    if post.is_some() {
        r.set_post(post);
    }
}

fn finish(r: &mut PcRenderer) -> Vec<u8> {
    r.end_frame();
    r.read_offscreen()
}

fn ball(p: &ModelParams) -> ModelId {
    if p.texture.is_some() { BALL_UV } else { BALL }
}

/// The card alone, straight ahead.
fn card(
    r: &mut PcRenderer,
    light: &Light,
    lamps: &[LocalLight],
    post: Option<&PostSettings>,
    p: &ModelParams,
) -> Vec<u8> {
    begin(r, light, post);
    r.set_local_lights(lamps);
    let model = if p.texture.is_some() { CARD_UV } else { CARD };
    r.draw_model_matrix(model, &at(0.0, 0.0, 0.0), Material::VertexLit, p);
    finish(r)
}

fn center(img: &[u8]) -> [u8; 3] {
    let i = ((H / 2 * W + W / 2) * 4) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

/// What the frame shows of the display-space color `c` under `post`.
fn shown(post: &PostSettings, c: [f32; 3]) -> [u8; 3] {
    tone(post, c).map(|v| (v * 255.0 + 0.5) as u8)
}

fn assert_near(got: [u8; 3], want: [u8; 3], tol: u8, what: &str) {
    assert!(
        got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= tol),
        "{what}: {got:?}, the reference says {want:?}"
    );
}

/// Runs `f` on the GPU T&L and then on the CPU one, telling it which.
fn both_paths(r: &mut PcRenderer, mut f: impl FnMut(&mut PcRenderer, &str)) {
    for (hw, name) in [(true, "gpu"), (false, "cpu")] {
        r.set_hw_tnl(hw);
        f(r, name);
    }
    r.set_hw_tnl(true);
}

const fn unit(v: u8) -> f32 {
    v as f32 / 255.0
}

fn vertex() -> [f32; 3] {
    [unit(VERTEX.r), unit(VERTEX.g), unit(VERTEX.b)]
}

const GLOW: Color = Color::rgb(255, 128, 40);

fn glowing(strength: f32) -> ModelParams {
    ModelParams {
        emissive: GLOW,
        emissive_strength: EmissiveStrength::new(strength),
        ..ModelParams::DEFAULT
    }
}

#[test]
fn the_emissive_reaches_the_target_times_its_strength_after_the_texture() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    if !r.post_hdr() {
        eprintln!("skipping: no float render targets");
        return;
    }
    both_paths(&mut r, |r, path| {
        for strength in [0.0, 0.5, 1.5, 4.0, 15.9375] {
            for (texture, texel) in [(None, [1.0; 3]), (Some(TINTED), TEXEL.map(unit))] {
                for gloss in [0, 1] {
                    let p = ModelParams {
                        texture,
                        gloss,
                        shading: Shading::Unlit,
                        ..glowing(strength)
                    };
                    let g = surface::glow(GLOW, p.emissive_strength);
                    let base = vertex();
                    let want = [0, 1, 2].map(|k| (base[k] + g[k]) * texel[k]);
                    let img = card(r, &SUN, &[], Some(&DARK), &p);
                    assert_near(
                        center(&img),
                        shown(&DARK, want),
                        2,
                        &format!("{path}, strength {strength}, {texture:?}, gloss {gloss}"),
                    );
                }
            }
        }
        // Without the float target the frame cuts at white, like any color.
        let img = card(r, &SUN, &[], None, &glowing(4.0));
        assert_eq!(center(&img)[0], 255, "{path}");
    });
}

/// Emissions of 1, 2, 4 and 16 times white in linear light, as the byte and
/// the strength that stand for them: `1.055 · light^(1/2.4) − 0.055`, over
/// the next sixteenth up. Worked out by hand, not by the engine.
const EMISSIONS: [(f32, u8, f32); 4] = [
    (1.0, 255, 1.0),
    (2.0, 251, 1.375),
    (4.0, 248, 1.875),
    (16.0, 254, 3.3125),
];

/// Linear light without a sun, an ambient or a lamp.
const NO_LIGHT: LinearLight = LinearLight {
    sun: Vec3::ZERO,
    ambient: Ambient::Flat(Vec3::ZERO),
    ..LinearLight::DEFAULT
};

/// The black card with nothing but an emission, under the base light or the
/// linear one.
fn emitter(
    r: &mut PcRenderer,
    linear: bool,
    fog: Fog,
    post: Option<&PostSettings>,
    p: ModelParams,
) -> Vec<u8> {
    begin(r, &Light { fog, ..SUN }, post);
    if linear {
        r.set_linear_light(Some(&NO_LIGHT));
    }
    let p = ModelParams {
        tint: Color::BLACK,
        ..p
    };
    r.draw_model_matrix(CARD, &at(0.0, 0.0, 0.0), Material::VertexLit, &p);
    let img = finish(r);
    let states = r.frame_times().linear_states;
    let lit = linear && p.shading != Shading::Unlit;
    assert_eq!(states, lit as u32, "the draw took the tier it was meant to");
    img
}

/// One emission gives one light under the base light and the linear one. The
/// exposure brings each to half of white, whose encoded byte is 188.
#[test]
fn an_emission_gives_the_same_light_in_both_tiers() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    if !r.post_hdr() {
        return;
    }
    let half = |light: f32| PostSettings {
        exposure: 0.5 / light,
        ..PostSettings::DEFAULT
    };
    both_paths(&mut r, |r, path| {
        for linear in [false, true] {
            for (light, byte, strength) in EMISSIONS {
                for (shading, metal) in [
                    (Shading::Gouraud, 0),
                    (Shading::Gouraud, 255),
                    (Shading::Unlit, 0),
                ] {
                    let p = ModelParams {
                        shading,
                        metal,
                        emissive: Color::rgb(byte, byte, byte),
                        emissive_strength: EmissiveStrength::new(strength),
                        ..ModelParams::DEFAULT
                    };
                    let what =
                        format!("{path}, linear {linear}, light {light}, {shading:?}, {metal}");
                    let img = emitter(r, linear, Fog::NONE, Some(&half(light)), p);
                    assert_near(center(&img), [188; 3], 2, &what);
                }
            }
            // White at the strengths themselves, by hand: 4.954 and 25.29.
            for (strength, light) in [(1.0, 1.0), (2.0, 4.954), (4.0, 25.29)] {
                let p = ModelParams {
                    emissive: Color::WHITE,
                    emissive_strength: EmissiveStrength::new(strength),
                    ..ModelParams::DEFAULT
                };
                let img = emitter(r, linear, Fog::NONE, Some(&half(light)), p);
                let what = format!("{path}, linear {linear}, white at {strength}");
                assert_near(center(&img), [188; 3], 2, &what);
            }
        }
    });
}

/// Nothing after the emission cuts it before its turn: the fog takes its
/// share of the whole, the 8-bit target cuts channel by channel, and the
/// bloom gets as much from the linear tier as from the base light.
#[test]
fn a_strong_emission_stays_whole_until_the_target() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    if !r.post_hdr() {
        return;
    }
    let bloom = PostSettings {
        bloom: Some(Bloom {
            threshold: 1.0,
            intensity: 1.0,
            radius: 0.8,
        }),
        exposure: 0.1,
        ..PostSettings::DEFAULT
    };
    // The card is 3 m away: half way through a black fog.
    let fog = Fog {
        color: Color::BLACK,
        near: 1.0,
        far: 5.0,
    };
    let gray = |byte: u8, strength| ModelParams {
        emissive: Color::rgb(byte, byte, byte),
        emissive_strength: EmissiveStrength::new(strength),
        ..ModelParams::DEFAULT
    };
    both_paths(&mut r, |r, path| {
        for (light, byte, strength) in EMISSIONS {
            // Half of the light is left (the linear tier mixes the fog in
            // linear light), and the exposure brings it to half of white.
            let post = PostSettings {
                exposure: 1.0 / light,
                ..PostSettings::DEFAULT
            };
            let img = emitter(r, true, fog, Some(&post), gray(byte, strength));
            assert_near(center(&img), [188; 3], 2, &format!("{path}, fog, {light}"));
        }
        // 4, 0.5 and 0 of light: the strength is the red's, and the green
        // still reads the byte of its half.
        let warm = ModelParams {
            emissive: Color::rgb(248, 100, 0),
            emissive_strength: EmissiveStrength::new(1.875),
            ..ModelParams::DEFAULT
        };
        for linear in [false, true] {
            let img = emitter(r, linear, Fog::NONE, None, warm);
            let what = format!("{path}, linear {linear}, 8 bits");
            assert_near(center(&img), [255, 188, 0], 2, &what);
        }
        let (byte, strength) = (EMISSIONS[3].1, EMISSIONS[3].2);
        let [base, lit] =
            [false, true].map(|l| emitter(r, l, Fog::NONE, Some(&bloom), gray(byte, strength)));
        evidence(&format!("bloom_base_{path}"), W, H, &base);
        evidence(&format!("bloom_linear_{path}"), W, H, &lit);
        let beside = ((H / 2 * W + W / 2 + 62) * 4) as usize;
        assert!(base[beside] > 60, "{path}: no halo: {}", base[beside]);
        let worst = base.iter().zip(&lit).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst <= Some(2), "{path}: the halos differ by {worst:?}");
    });
}

#[test]
fn the_fog_covers_a_strong_emissive_by_its_share() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    if !r.post_hdr() {
        return;
    }
    let fog_color = Color::rgb(40, 60, 90);
    let foggy = Light {
        fog: Fog {
            color: fog_color,
            near: 1.0,
            far: 5.0,
        },
        ..SUN
    };
    // The card is 3 m away: half way through the fog.
    let f = [fog_color.r, fog_color.g, fog_color.b].map(unit);
    both_paths(&mut r, |r, path| {
        let p = ModelParams {
            shading: Shading::Unlit,
            ..glowing(4.0)
        };
        let (g, base) = (surface::glow(GLOW, p.emissive_strength), vertex());
        let want = [0, 1, 2].map(|k| (base[k] + g[k]) * 0.5 + f[k] * 0.5);
        let img = card(r, &foggy, &[], Some(&DARK), &p);
        assert_near(center(&img), shown(&DARK, want), 3, path);
    });
}

#[test]
fn strength_4_lights_a_bloom_at_threshold_1_and_white_does_not() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    if !r.post_hdr() {
        return;
    }
    let bloom = PostSettings {
        bloom: Some(Bloom {
            threshold: 1.0,
            intensity: 1.0,
            radius: 0.8,
        }),
        ..PostSettings::DEFAULT
    };
    // The bloom's knee starts under the threshold: an emissive at the knee's
    // foot (half of 1.0 in linear light) shows what strength alone adds.
    let lamp = |strength: f32| ModelParams {
        tint: Color::BLACK,
        emissive: Color::rgb(180, 180, 180),
        emissive_strength: EmissiveStrength::new(strength),
        ..ModelParams::DEFAULT
    };
    // Outside the card (its edge is at x = 1 m: 52 px from the center).
    let beside = |img: &[u8]| {
        let i = ((H / 2 * W + W / 2 + 62) * 4) as usize;
        img[i]
    };
    both_paths(&mut r, |r, path| {
        let one = card(r, &SUN, &[], Some(&bloom), &lamp(1.0));
        let four = card(r, &SUN, &[], Some(&bloom), &lamp(4.0));
        evidence(&format!("bloom_strength_1_{path}"), W, H, &one);
        evidence(&format!("bloom_strength_4_{path}"), W, H, &four);
        assert_eq!(beside(&one), 0, "{path}: strength 1 stays under 1.0");
        assert!(
            beside(&four) > 60,
            "{path}: no halo beside a strength of 4: {}",
            beside(&four)
        );
    });
}

#[test]
fn a_metal_keeps_the_ambient_and_loses_the_lights_diffuse() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let lamp = LocalLight::point(Vec3::new(0.0, 0.0, -2.0), Color::rgb(90, 90, 90), 4.0);
    // The lamp is 2 m from the card, straight on.
    let att = (1.0f32 - 4.0 / 16.0).powi(2);
    both_paths(&mut r, |r, path| {
        for metal in [0u8, 128, 255] {
            for lamps in [&[][..], &[lamp][..]] {
                let p = ModelParams {
                    metal,
                    ..ModelParams::DEFAULT
                };
                let share = surface::diffuse(metal);
                let sun = SUN.ambient + (1.0 - SUN.ambient) * share;
                let local = lamps.len() as f32 * unit(90) * att * share;
                let want = vertex().map(|a| ((a * (sun + local)).min(1.0) * 255.0) as u8);
                let img = card(r, &SUN, lamps, None, &p);
                assert_near(
                    center(&img),
                    want,
                    3,
                    &format!("{path}, metal {metal}, {} lamps", lamps.len()),
                );
            }
        }
    });
}

#[test]
fn a_metals_highlight_takes_its_color() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    if !r.post_hdr() {
        return;
    }
    let lamp = LocalLight::point(Vec3::new(0.0, 0.0, -2.0), Color::WHITE, 4.0);
    // Nothing but the highlight: what the gloss adds to the same draw.
    both_paths(&mut r, |r, path| {
        for lamps in [&[][..], &[lamp][..]] {
            let mut light = |metal: u8, gloss: u8| {
                let p = ModelParams {
                    metal,
                    gloss,
                    texture: Some(TINTED),
                    ..ModelParams::DEFAULT
                };
                let img = card(r, &SUN, lamps, Some(&DARK), &p);
                center(&img).map(|v| {
                    trino_core::post::encode(trino_core::post::decode(unit(v)) / DARK.exposure)
                })
            };
            let mut highlight = |metal| {
                let (on, off) = (light(metal, 160), light(metal, 0));
                [0, 1, 2].map(|k| on[k] - off[k])
            };
            let (white, half, full) = (highlight(0), highlight(128), highlight(255));
            let what = format!("{path}, {} lamps: {white:?} {full:?}", lamps.len());
            assert!(white[0] > 0.5, "a highlight to tint: {what}");
            let albedo = [0, 1, 2].map(|k| vertex()[k] * unit(TEXEL[k]));
            for (metal, got) in [(0, white), (128, half), (255, full)] {
                let tint = surface::highlight(albedo, metal);
                for k in 0..3 {
                    let want = white[0] * tint[k];
                    assert!(
                        (got[k] - want).abs() < 0.05 * white[0],
                        "metal {metal}, channel {k}: {} for {want}: {what}",
                        got[k]
                    );
                }
            }
        }
    });
}

static RELIEF: SurfaceLayers = SurfaceLayers::new(CONTROL, 1.0)
    .with(
        0,
        SurfaceLayer::new(RAMP, 2.0, LayerBlend::Height { sharpness: 64 }),
    )
    .with_relief(60);

/// Weighed by the vertex colors.
static PAINTED: SurfaceLayers = SurfaceLayers::painted().with(
    0,
    SurfaceLayer::new(RAMP, 2.0, LayerBlend::Height { sharpness: 64 }),
);

/// Every kind of draw the two fields reach: a grid of balls.
fn kinds(r: &mut PcRenderer) -> Vec<(&'static str, ModelParams)> {
    let shiny = ModelParams {
        gloss: 120,
        metal: 200,
        ..ModelParams::DEFAULT
    };
    let layers = r.surface_layers(&RELIEF);
    let painted = r.surface_layers(&PAINTED);
    assert_ne!(layers, painted);
    vec![
        ("strong", glowing(4.0)),
        ("weak", glowing(0.25)),
        (
            "metal without gloss",
            ModelParams {
                metal: 200,
                ..ModelParams::DEFAULT
            },
        ),
        ("metal", shiny),
        (
            "textured metal",
            ModelParams {
                texture: Some(TINTED),
                ..shiny
            },
        ),
        (
            "both",
            ModelParams {
                emissive: Color::rgb(30, 60, 120),
                emissive_strength: EmissiveStrength::new(2.5),
                ..shiny
            },
        ),
        (
            "flat",
            ModelParams {
                shading: Shading::Flat,
                metal: 128,
                ..glowing(3.0)
            },
        ),
        (
            "relief",
            ModelParams {
                texture: Some(TINTED),
                layers,
                ..shiny
            },
        ),
        (
            "painted",
            ModelParams {
                texture: Some(TINTED),
                layers: painted,
                emissive: GLOW,
                emissive_strength: EmissiveStrength::new(2.0),
                ..shiny
            },
        ),
        (
            "translucent",
            ModelParams {
                tint: Color::rgba(255, 255, 255, 140),
                ..glowing(4.0)
            },
        ),
        (
            "additive",
            ModelParams {
                blend: Blend::Add,
                ..glowing(2.0)
            },
        ),
    ]
}

#[test]
fn both_tnl_paths_draw_the_same_materials() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let tilted = Light {
        dir: Vec3::new(0.35, -0.5, 0.8).normalized(),
        ..SUN
    };
    let foggy = Light {
        fog: Fog {
            color: Color::rgb(80, 90, 120),
            near: 1.0,
            far: 8.0,
        },
        ..tilted
    };
    let lamp = LocalLight::point(Vec3::new(0.4, 0.2, -1.0), Color::rgb(255, 210, 150), 3.0);
    let kinds = kinds(&mut r);
    // Seen through a dark exposure (what lies past white counts) and as is.
    for post in [None, Some(&DARK)] {
        for (scene, light, lamps) in [
            ("plain", &tilted, &[][..]),
            ("fog", &foggy, &[][..]),
            ("lamp", &tilted, &[lamp][..]),
        ] {
            let d = tnl_oracle::compare(&mut r, |r| {
                begin(r, light, post);
                r.set_local_lights(lamps);
                for (i, (_, p)) in kinds.iter().enumerate() {
                    let m = at(i as f32 % 5.0 * 1.1 - 2.2, (i / 5) as f32 * 1.2 - 0.6, 0.0);
                    r.draw_model_matrix(ball(p), &m, Material::VertexLit, p);
                }
                finish(r)
            });
            let Some(d) = d else { return };
            let name = format!("{scene}{}", if post.is_some() { "_dark" } else { "" });
            let (w, h, rgba) = d.side_by_side();
            evidence(&format!("paths_{name}"), w, h, &rgba);
            assert_eq!(d.gpu_draws, kinds.len() as u32, "{name}");
            d.assert_within(&name);
            println!("{name}: {d}");
        }
    }
}

#[test]
fn copies_and_submeshes_carry_the_material() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let p = ModelParams {
        gloss: 120,
        metal: 220,
        ..glowing(3.0)
    };
    let spots = [-1.2f32, 0.0, 1.2].map(|x| at(x, 0.0, 0.0));
    both_paths(&mut r, |r, path| {
        begin(r, &SUN, Some(&DARK));
        r.draw_model_instances(BALL, &spots.map(Instance::new), &p);
        let copies = finish(r);
        begin(r, &SUN, Some(&DARK));
        for m in &spots {
            r.draw_model_matrix(BALL, m, Material::VertexLit, &p);
        }
        assert!(copies == finish(r), "{path}: instanced copies");

        // One surface with the fields, one without; the call carries neither.
        let plain = SubmeshSurface::of(&ModelParams::DEFAULT);
        let surfaces = [SubmeshSurface::of(&p), plain];
        begin(r, &SUN, Some(&DARK));
        r.draw_model_submeshes(
            PAIR,
            &spots[1],
            Material::VertexLit,
            &ModelParams::DEFAULT,
            &surfaces,
        );
        let split = finish(r);
        begin(r, &SUN, Some(&DARK));
        r.draw_model_matrix(PAIR, &spots[1], Material::VertexLit, &p.only_submesh(0));
        let other = ModelParams::DEFAULT.only_submesh(1);
        r.draw_model_matrix(PAIR, &spots[1], Material::VertexLit, &other);
        assert!(split == finish(r), "{path}: submesh surfaces");
        begin(r, &SUN, Some(&DARK));
        r.draw_model_matrix(PAIR, &spots[1], Material::VertexLit, &ModelParams::DEFAULT);
        assert!(split != finish(r), "{path}: the surfaces change the frame");
    });
}

#[test]
fn a_strong_emissive_makes_lava_of_the_water() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    if !r.post_hdr() {
        return;
    }
    let lava = |strength: f32| ModelParams {
        water: Some(Water {
            wave_amplitude: 0.0,
            ..Water::DEFAULT
        }),
        emissive: Color::rgb(200, 60, 10),
        emissive_strength: EmissiveStrength::new(strength),
        ..ModelParams::DEFAULT
    };
    let draw = |r: &mut PcRenderer, p: &ModelParams| {
        begin(r, &SUN, Some(&DARK));
        r.set_water(0.5, &[]);
        r.draw_model_matrix(SHEET, &at(0.0, 0.0, 0.0), Material::VertexLit, p);
        finish(r)
    };
    both_paths(&mut r, |r, path| {
        let (one, six) = (draw(r, &lava(1.0)), draw(r, &lava(6.0)));
        let (a, b) = (center(&one)[0], center(&six)[0]);
        // 200/255 · 6 is 4.7 of the frame's white; 1.0 of it reads as this.
        let white = shown(&DARK, [1.0; 3])[0];
        assert!(b > a && b > white + 60, "{path}: {a} -> {b}, white {white}");
    });
    let d = tnl_oracle::compare(&mut r, |r| draw(r, &lava(6.0)));
    if let Some(d) = d {
        d.assert_within("lava");
    }
}

#[test]
fn the_console_profiles_draw_the_frame_they_drew_before() {
    let _g = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        let mut draw = |fields: bool| {
            begin(&mut r, &SUN, None);
            for (i, x) in [-1.1f32, 0.0, 1.1].into_iter().enumerate() {
                let p = ModelParams {
                    emissive: Color::rgb(60, 30, 10),
                    gloss: 90,
                    texture: (i == 1).then_some(TINTED),
                    ..ModelParams::DEFAULT
                };
                let p = if fields {
                    ModelParams {
                        emissive_strength: EmissiveStrength::new(4.0),
                        metal: 255,
                        ..p
                    }
                } else {
                    p
                };
                r.draw_model_matrix(ball(&p), &at(x, 0.0, 0.0), Material::VertexLit, &p);
            }
            finish(&mut r)
        };
        let before = draw(false);
        assert!(before.chunks(4).any(|p| p[0] > 60), "something is drawn");
        assert!(before == draw(true), "{profile:?} changed");
    }
}

/// Milliseconds of the GPU and of the CPU per frame of 400 draws, with the
/// fields at their defaults and set, five alternated pairs per path:
/// `cargo test --release -p trino-platform-pc --test material_surface --
/// --ignored --nocapture cost`.
#[test]
#[ignore = "a measurement"]
fn cost_of_the_fields_per_draw() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(1920, 1080);
    let lit = ModelParams {
        gloss: 120,
        emissive: Color::rgb(20, 10, 5),
        ..ModelParams::DEFAULT
    };
    let set = ModelParams {
        emissive_strength: EmissiveStrength::new(4.0),
        metal: 200,
        ..lit
    };
    const DRAWS: usize = 400;
    let block = |r: &mut PcRenderer, p: &ModelParams| {
        const FRAMES: u32 = 16;
        let mut cpu = std::time::Duration::ZERO;
        let start = std::time::Instant::now();
        for _ in 0..FRAMES {
            let t = std::time::Instant::now();
            begin(r, &SUN, Some(&PostSettings::DEFAULT));
            for i in 0..DRAWS {
                let m = at(
                    (i % 25) as f32 * 0.2 - 2.4,
                    (i / 25) as f32 * 0.2 - 1.6,
                    0.0,
                );
                r.draw_model_matrix(BALL, &m, Material::VertexLit, p);
            }
            r.end_frame();
            cpu += t.elapsed();
        }
        r.read_offscreen(); // waits for the GPU
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3 / FRAMES as f64;
        (ms(start.elapsed()), ms(cpu))
    };
    // The best of five short blocks: another program's work only ever adds.
    let run = |r: &mut PcRenderer, p: &ModelParams| {
        let mut best = (f64::MAX, f64::MAX);
        for _ in 0..5 {
            let (frame, cpu) = block(r, p);
            best = (best.0.min(frame), best.1.min(cpu));
        }
        best
    };
    for (hw, path) in [(true, "gpu T&L"), (false, "cpu T&L")] {
        r.set_hw_tnl(hw);
        run(&mut r, &lit);
        run(&mut r, &set);
        let (mut frame, mut cpu) = (Vec::new(), Vec::new());
        for pair in 0..5 {
            let (a, b) = if pair % 2 == 0 {
                let a = run(&mut r, &lit);
                (a, run(&mut r, &set))
            } else {
                let b = run(&mut r, &set);
                (run(&mut r, &lit), b)
            };
            println!(
                "{path} pair {pair}: default {:.3} ms (cpu {:.3}), set {:.3} ms (cpu {:.3})",
                a.0, a.1, b.0, b.1
            );
            frame.push(b.0 - a.0);
            cpu.push(b.1 - a.1);
        }
        for (what, mut d) in [("frame", frame), ("cpu", cpu)] {
            d.sort_by(f64::total_cmp);
            println!(
                "{path} {what}: median {:+.3} ms = {:+.2} us per draw ({:+.3}..{:+.3})",
                d[2],
                d[2] * 1e3 / DRAWS as f64,
                d[0],
                d[4]
            );
        }
    }
}
