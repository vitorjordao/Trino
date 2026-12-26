//! The draw modes of ADR 0085 (issue #222, items 4 and 5): a texture cut at
//! the game's alpha, in the scene and in the shadow map, the back faces
//! alone, and a draw that multiplies what is behind it. Each against numbers
//! worked out here or the core's reference, on both T&L paths, for models,
//! instances and dynamic meshes, in the frame's three lights; the golden
//! pictures; and what a frame that asks for none of it, or a console profile,
//! draws. GPU-gated like the goldens.

use std::path::PathBuf;

use trino_asset_pipeline::primitive::{Pivot, Primitive, Shape};
use trino_core::lit::{Ambient, LinearBlend, LinearLight};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, TMDL_MAGIC};
use trino_core::{
    Blend, Caps, Color, DrawFlags, DynVertex, DynamicMesh, EmissiveStrength, Fog, Instance, Light,
    LightShadow, LocalLight, Mat34, Material, ModelId, ModelParams, PostSettings, Renderer,
    Shading, ShadowCast, ShadowSettings, SpriteId, SubmeshSurface, TexFilter, TextureImage,
    UvScroll, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const SHEET: ModelId = ModelId(1);
const BALL: ModelId = ModelId(2);
const WEDGE: ModelId = ModelId(3);
const FLOOR: ModelId = ModelId(4);
/// Two sheets, side by side, a submesh each.
const PAIR: ModelId = ModelId(5);
const TREE: ModelId = ModelId(6);
/// Where a test puts meshes of its own.
const OWN: ModelId = ModelId(50);
/// Eight columns of one alpha each ([`ALPHAS`]).
const STRIP: SpriteId = SpriteId(9);
/// White at alpha 128: a draw with it can't go on the GPU path.
const VEIL: SpriteId = SpriteId(10);
/// A soft-edged leaf.
const LEAF: SpriteId = SpriteId(11);
/// An opaque checkerboard.
const TILES: SpriteId = SpriteId(12);
/// Binary alpha, half of it: a mask the GPU path cuts by itself.
const MASK: SpriteId = SpriteId(13);

const ALPHAS: [u8; 8] = [255, 0, 63, 64, 127, 128, 200, 254];
const BACK: Color = Color::rgb(200, 150, 100);
const W: u32 = 320;
const H: u32 = 240;

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn blob(v: &[DynVertex], i: &[u16]) -> Vec<u8> {
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(v, i)
    };
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut b).unwrap();
    b
}

/// A 4 m sheet in the XY plane, facing −Z, `u` from 0 at −X to 1 at +X.
fn sheet() -> ([DynVertex; 4], [u16; 6]) {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v = [(-2.0, -2.0), (-2.0, 2.0), (2.0, 2.0), (2.0, -2.0)].map(|(x, y)| DynVertex {
        uv: Vec2::new(x * 0.25 + 0.5, 0.5 - y * 0.25),
        ..DynVertex::new(Vec3::new(x, y, 0.0), n, Color::WHITE)
    });
    (v, [0, 1, 2, 0, 2, 3])
}

fn prim(shape: Shape, color: [u8; 4], pivot: Pivot) -> Vec<u8> {
    let p = Primitive {
        shape,
        color,
        pivot,
        segments: 24,
        ..Primitive::default()
    };
    p.build().encode().unwrap()
}

/// One model of `parts`, a submesh each.
fn with_submeshes(parts: &[(Vec<DynVertex>, Vec<u16>)]) -> Vec<u8> {
    let (mut v, mut i, mut ranges) = (Vec::new(), Vec::new(), Vec::new());
    for (pv, pi) in parts {
        let base = v.len() as u16;
        ranges.push((i.len() as u32, pi.len() as u32));
        v.extend_from_slice(pv);
        i.extend(pi.iter().map(|k| k + base));
    }
    let mut b = blob(&v, &i);
    assert_eq!(&b[..4], TMDL_MAGIC);
    let mut body = (parts.len() as u32).to_le_bytes().to_vec();
    for (k, (first, count)) in ranges.iter().enumerate() {
        for w in [*first, *count, 0, k as u32, 1] {
            body.extend_from_slice(&w.to_le_bytes());
        }
        for f in [0.0f32, 0.0, 0.0, 9.0] {
            body.extend_from_slice(&f.to_le_bytes());
        }
    }
    b.extend_from_slice(b"SUBM");
    b.extend_from_slice(&(body.len() as u32).to_le_bytes());
    b.extend_from_slice(&body);
    b
}

/// A `w` × `h` card at `x`, turned `turn` radians about Y, from `y` up.
fn card(x: f32, y: f32, (w, h): (f32, f32), turn: f32, c: Color) -> (Vec<DynVertex>, Vec<u16>) {
    let (s, k) = turn.sin_cos();
    let n = Vec3::new(s, 0.0, -k);
    let v = [(-0.5, 0.0), (-0.5, 1.0), (0.5, 1.0), (0.5, 0.0)].map(|(a, b)| DynVertex {
        uv: Vec2::new(a + 0.5, 1.0 - b),
        ..DynVertex::new(Vec3::new(x + a * w * k, y + b * h, a * w * s), n, c)
    });
    (v.to_vec(), vec![0, 1, 2, 0, 2, 3])
}

fn leaf() -> Vec<u8> {
    let mut px = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            let (u, v) = (x as f32 / 31.5 - 1.0, y as f32 / 31.5 - 1.0);
            // Three lobes with soft edges and a hole in the middle.
            let r = (u * u + v * v).sqrt();
            let lobes = 0.72 + 0.24 * (3.0 * v.atan2(u) + 0.6).cos();
            let a = ((lobes - r) * 3.0).clamp(0.0, 1.0) * ((r - 0.12) * 5.0).clamp(0.0, 1.0);
            px.extend([70 + x as u8, 150 - y as u8, 60, (a * 255.0) as u8]);
        }
    }
    px
}

fn upload(r: &mut PcRenderer) {
    let (v, i) = sheet();
    r.upload_mesh(SHEET, blob(&v, &i));
    r.upload_mesh(
        BALL,
        prim(
            Shape::Sphere { radius: 0.7 },
            [210, 120, 80, 255],
            Pivot::Center,
        ),
    );
    r.upload_mesh(
        WEDGE,
        prim(
            Shape::Ramp {
                size: [1.2, 0.9, 1.4],
            },
            [120, 190, 140, 255],
            Pivot::Center,
        ),
    );
    r.upload_mesh(
        FLOOR,
        prim(
            Shape::Plane { size: [14.0, 14.0] },
            [214, 202, 172, 255],
            Pivot::Center,
        ),
    );
    let side = |x: f32| card(x, -1.0, (2.0, 2.0), 0.0, Color::WHITE);
    r.upload_mesh(PAIR, with_submeshes(&[side(-1.1), side(1.1)]));
    let trunk = Color::rgb(120, 85, 60);
    let mut crown = card(0.0, 0.5, (1.8, 1.8), 0.5, Color::WHITE);
    let (more, _) = card(0.0, 0.5, (1.8, 1.8), 2.0, Color::WHITE);
    crown.0.extend(more);
    crown.1.extend([4, 5, 6, 4, 6, 7]);
    r.upload_mesh(
        TREE,
        with_submeshes(&[card(0.0, 0.0, (0.16, 1.2), 0.0, trunk), crown]),
    );
    let strip: Vec<u8> = (0..8 * 4)
        .flat_map(|k| [40, 90, 220, ALPHAS[k % 8]])
        .collect();
    r.upload_sprite(STRIP, 8, 4, &strip);
    r.upload_sprite(VEIL, 4, 4, &[255, 255, 255, 128].repeat(16));
    r.upload_sprite(LEAF, 64, 64, &leaf());
    let tiles: Vec<u8> = (0..64)
        .flat_map(|k| {
            let on = (k % 8 / 2 + k / 16) % 2 == 0;
            if on {
                [240, 236, 220, 255]
            } else {
                [120, 160, 190, 255]
            }
        })
        .collect();
    r.upload_sprite(TILES, 8, 8, &tiles);
    let mask: Vec<u8> = (0..64)
        .flat_map(|k| [250, 220, 40, if k % 8 < 4 { 255 } else { 0 }])
        .collect();
    r.upload_sprite(MASK, 8, 8, &mask);
}

fn renderer(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            if profile == SimProfile::Native {
                r.set_internal_size(W, H);
            }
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

fn at(x: f32, y: f32, z: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(x, y, z))
}

/// Unlit: its tint is its color from anywhere.
fn paint(tint: Color) -> ModelParams {
    ModelParams {
        shading: Shading::Unlit,
        ..ModelParams::tinted(tint)
    }
}

fn front() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 0.0, -5.0),
        target: Vec3::ZERO,
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

/// What lights a frame: per vertex, per pixel by a lamp, or in linear light.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lit {
    Sun,
    Lamp,
    Linear,
    /// In linear light, by a lamp whose shadow has a map (ADR 0084).
    Marked,
}

const LITS: [Lit; 4] = [Lit::Sun, Lit::Lamp, Lit::Linear, Lit::Marked];

const LAMP: LocalLight =
    LocalLight::point(Vec3::new(-1.2, 0.9, -2.6), Color::rgb(255, 180, 90), 9.0);

fn light(r: &mut PcRenderer, lit: Lit, sun: &Light) {
    r.set_light(sun);
    match lit {
        Lit::Sun => {}
        Lit::Lamp => r.set_local_lights(&[LAMP]),
        Lit::Marked => {
            r.set_linear_light(Some(&LinearLight::from_light(sun)));
            r.set_local_lights(&[LAMP]);
            r.set_light_shadows(&[LightShadow::of(&LAMP)]);
        }
        Lit::Linear => {
            r.set_linear_light(Some(&LinearLight::from_light(sun)));
        }
    }
}

fn frame(r: &mut PcRenderer, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    frame_from(r, &front(), draw)
}

fn frame_from(r: &mut PcRenderer, camera: &Camera3, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    r.begin_frame(BACK);
    r.set_camera(camera);
    r.set_light(&DEFAULT_LIGHT);
    draw(r);
    r.end_frame();
    r.read_offscreen()
}

fn px(img: &[u8], (x, y): (u32, u32)) -> [u8; 3] {
    let i = ((y * W + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

/// The pixel `p` falls in.
fn project(camera: &Camera3, p: Vec3) -> (u32, u32) {
    let v = camera.view().transform_point(p);
    let focal = H as f32 * 0.5 / (camera.fov_y * 0.5).tan();
    let x = W as f32 * 0.5 + v.x * focal / v.z;
    let y = H as f32 * 0.5 - v.y * focal / v.z;
    (x as u32, y as u32)
}

#[track_caller]
fn close(what: &str, got: [u8; 3], want: [f32; 3], tol: f32) {
    let ok = got
        .iter()
        .zip(want)
        .all(|(&g, w)| (g as f32 - w).abs() <= tol);
    assert!(ok, "{what}: {got:?}, not {want:?}");
}

fn rgb(c: Color) -> [f32; 3] {
    [c.r as f32, c.g as f32, c.b as f32]
}

/// `dst` times `src` at opacity `a`, encoded, by hand.
fn times(dst: [f32; 3], src: [f32; 3], a: f32) -> [f32; 3] {
    [0, 1, 2].map(|k| dst[k] * (src[k] / 255.0 * a + 1.0 - a))
}

/// How a sheet reaches the renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Model,
    Instance,
    Dynamic,
}

const WAYS: [Way; 3] = [Way::Model, Way::Instance, Way::Dynamic];

fn put(r: &mut PcRenderer, way: Way, m: &Mat34, p: &ModelParams) {
    match way {
        Way::Model => r.draw_model_matrix(SHEET, m, Material::VertexLit, p),
        Way::Instance => r.draw_model_instances(SHEET, &[Instance::new(*m)], p),
        Way::Dynamic => {
            let (v, i) = sheet();
            let mesh = DynamicMesh::new(&v, &i);
            let mesh = p.texture.map_or(mesh, |t| mesh.textured(t));
            r.draw_mesh(&mesh, m, p);
        }
    }
}

/// The strip, texel by texel.
fn strip() -> ModelParams {
    ModelParams {
        texture: Some(STRIP),
        filter: TexFilter::Point,
        ..ModelParams::DEFAULT
    }
}

/// The middle of the strip's column `k` on a sheet, sheet space.
fn column(k: usize) -> f32 {
    (k as f32 + 0.5) * 0.5 - 2.0
}

/// A draw keeps the texels at or past the cutoff, to the step, and nothing of
/// the others: they show what is behind and write no depth. Whatever is kept
/// is opaque and hides what is drawn after it, farther.
#[test]
fn a_texture_is_cut_at_the_alpha_the_game_says() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let cam = front();
    let green = Color::rgb(30, 200, 60);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for lit in LITS {
            for way in WAYS {
                for (cutoff, first) in [
                    (0.0, 0),
                    (0.1, 26),
                    (63.0 / 255.0, 63),
                    (64.0 / 255.0, 64),
                    (0.5, 128),
                    (127.0 / 255.0, 127),
                    (0.7, 179),
                    (1.0, 255),
                    (f32::NAN, 128),
                ] {
                    let what = format!("{way:?}, {lit:?}, hw {hw}, cut at {cutoff}");
                    let img = frame(&mut r, |r| {
                        light(r, lit, &DEFAULT_LIGHT);
                        r.set_alpha_cutoff(Some(cutoff));
                        put(r, way, &at(0.0, 0.0, 0.0), &strip());
                        r.set_alpha_cutoff(None);
                        // (Wide enough to be behind every column.)
                        let wide = Mat34::from_rotation_scale_translation(
                            Vec3::ZERO,
                            Vec3::new(1.5, 1.5, 1.0),
                            Vec3::new(0.0, 0.0, 1.0),
                        );
                        put(r, Way::Model, &wide, &paint(green));
                    });
                    if hw {
                        assert_eq!(r.stats().tnl.pc_gpu_draws, 2, "{what}: on the GPU");
                    }
                    for (k, a) in ALPHAS.iter().enumerate() {
                        let got = px(&img, project(&cam, Vec3::new(column(k), 0.3, 0.0)));
                        let kept = got != [30, 200, 60];
                        assert_eq!(kept, *a >= first, "{what}: alpha {a}, {got:?}");
                        // (Kept whole: no share of the green behind it.)
                        assert!(!kept || got[2] > got[1], "{what}: alpha {a}, {got:?}");
                    }
                }
            }
        }
    }
}

/// Without a cutoff a texture that blends goes on blending, and a mask is
/// cut at a half as always; the cutoff leaves alone the draws that blend for
/// another reason, and opaque textures.
#[test]
fn a_cutoff_touches_only_opaque_draws_with_holes() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let cases = [
        (
            "tinted glass",
            ModelParams {
                tint: Color::rgba(255, 255, 255, 120),
                ..strip()
            },
        ),
        (
            "marked",
            ModelParams {
                flags: DrawFlags::BLEND,
                ..strip()
            },
        ),
        (
            "added",
            ModelParams {
                blend: Blend::Add,
                ..strip()
            },
        ),
        (
            "multiplied",
            ModelParams {
                blend: Blend::Multiply,
                ..strip()
            },
        ),
        (
            "opaque texture",
            ModelParams {
                texture: Some(TILES),
                ..ModelParams::DEFAULT
            },
        ),
        ("no texture", ModelParams::DEFAULT),
    ];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for lit in LITS {
            for way in WAYS {
                for (name, p) in &cases {
                    let mut shot = |cutoff| {
                        frame(&mut r, |r| {
                            light(r, lit, &DEFAULT_LIGHT);
                            r.set_alpha_cutoff(cutoff);
                            put(r, way, &at(0.0, 0.0, 0.0), p);
                        })
                    };
                    let what = format!("{name}: {way:?}, {lit:?}, hw {hw}");
                    assert!(shot(Some(0.9)) == shot(None), "{what}");
                }
            }
        }
        // A mask and one half are the same cut on the GPU, byte for byte.
        let mask = ModelParams {
            texture: Some(MASK),
            ..ModelParams::DEFAULT
        };
        let mut shot = |cutoff| {
            frame(&mut r, |r| {
                r.set_alpha_cutoff(cutoff);
                put(r, Way::Model, &at(0.0, 0.0, 0.0), &mask);
            })
        };
        if hw {
            assert!(shot(Some(0.5)) == shot(None), "a mask at one half");
        }
        assert!(shot(Some(0.0)) != shot(Some(0.5)), "hw {hw}: 0 cuts none");
    }
}

/// A mask has its own cut, at one half, and so its own way into every path:
/// filtered between its last solid texel and its first empty one, its edge
/// is where the ramp passes the game's number.
#[test]
fn a_mask_is_cut_at_the_games_number_too() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let cam = front();
    let mask = ModelParams {
        texture: Some(MASK),
        filter: TexFilter::Bilinear,
        ..ModelParams::DEFAULT
    };
    // Its alpha is 4.5 − 8u between the texel centers, `u` = x / 4 + 0.5:
    // 0.7 at x = −0.1 and 0.3 at x = 0.1.
    let probes = [(-0.1, 0.7), (0.1, 0.3)];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for lit in LITS {
            for way in WAYS {
                for cutoff in [0.15, 0.5, 0.85] {
                    let what = format!("{way:?}, {lit:?}, hw {hw}, cut at {cutoff}");
                    let img = frame(&mut r, |r| {
                        light(r, lit, &DEFAULT_LIGHT);
                        r.set_alpha_cutoff(Some(cutoff));
                        put(r, way, &at(0.0, 0.0, 0.0), &mask);
                    });
                    for (x, alpha) in probes {
                        let got = px(&img, project(&cam, Vec3::new(x, 0.3, 0.0)));
                        let kept = got != [BACK.r, BACK.g, BACK.b];
                        assert_eq!(kept, alpha > cutoff, "{what}: alpha {alpha}, {got:?}");
                    }
                }
            }
        }
    }
}

/// Seen from under a card held over the floor, with the light straight down.
fn below() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 1.6, -5.5),
        target: Vec3::new(0.0, 0.2, 0.0),
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

const NOON: Light = Light {
    dir: Vec3::new(0.0, -1.0, 0.0),
    ambient: 0.35,
    fog: Fog::NONE,
    ..Light::DEFAULT
};

const SHADOWS: ShadowSettings = ShadowSettings {
    distance: 12.0,
    softness: 0,
    ..ShadowSettings::DEFAULT
};

/// A sheet laid flat, 3 m up: its `u` along +X.
fn flat(x: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(
        Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
        Vec3::ONE,
        Vec3::new(x, 3.0, 0.0),
    )
}

/// A lamp over the flat sheets, the only light of its frame: what they hide
/// of the floor is [`SPREAD`] times as wide as they are.
const TORCH: LocalLight =
    LocalLight::point(Vec3::new(0.0, 9.0, 0.0), Color::WHITE, 30.0).with_intensity(0.6);
const SPREAD: f32 = 1.5;

/// `lamp` alone, its shadow mapped: no sun, and no sun's map.
fn torch(r: &mut PcRenderer, lamp: &LocalLight) {
    r.set_linear_light(Some(&LinearLight {
        sun: Vec3::ZERO,
        ambient: Ambient::Flat(Vec3::new(0.04, 0.04, 0.04)),
        ..LinearLight::DEFAULT
    }));
    r.set_local_lights(&[*lamp]);
    r.set_light_shadows(&[LightShadow::of(lamp).with_softness(0)]);
}

/// Is the floor at `x` darker in `img` than without a caster? (A step off
/// the middle row, away from the card's own edges.)
fn dark(img: &[u8], bare: &[u8], x: f32) -> bool {
    let q = project(&below(), Vec3::new(x, 0.0, 0.2));
    let sum = |c: [u8; 3]| c.iter().map(|&v| v as i32).sum::<i32>();
    sum(px(bare, q)) - sum(px(img, q)) > 60
}

fn floor(r: &mut PcRenderer) {
    let m = at(0.0, 0.0, 0.0);
    r.draw_model_matrix(FLOOR, &m, Material::VertexLit, &ModelParams::DEFAULT);
}

/// The holes of a leaf are the holes of its shadow, at the same alpha: the
/// floor under a column of the strip is dark exactly where the column is
/// kept. On the sun's map, and on a marked lamp's in a frame without one.
#[test]
fn the_shadow_has_the_holes_of_the_texture() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let cam = below();
    let surfaces = [STRIP, TILES].map(|t| {
        SubmeshSurface::of(&ModelParams {
            texture: Some(t),
            double_sided: true,
            ..strip()
        })
    });
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Caster {
        One(Way),
        /// The strip on the pair's left sheet, tiles on its right.
        Pair,
    }
    let casters = [
        Caster::One(Way::Model),
        Caster::One(Way::Instance),
        Caster::One(Way::Dynamic),
        Caster::Pair,
    ];
    let shot = |r: &mut PcRenderer, lit, cutoff, caster: Option<Caster>, scroll: f32| {
        frame_from(r, &cam, |r| {
            match lit {
                Some(lit) => {
                    light(r, lit, &NOON);
                    r.set_shadows(Some(&SHADOWS));
                }
                None => torch(r, &TORCH),
            }
            r.set_water(1.0, &[]);
            floor(r);
            r.set_alpha_cutoff(cutoff);
            let p = ModelParams {
                shadow: ShadowCast::Mesh,
                double_sided: true,
                uv_scroll: UvScroll::new(scroll, 0.0),
                ..strip()
            };
            match caster {
                None => {}
                Some(Caster::One(way)) => put(r, way, &flat(0.0), &p),
                Some(Caster::Pair) => {
                    r.draw_model_submeshes(PAIR, &flat(0.0), Material::VertexLit, &p, &surfaces);
                }
            }
        })
    };
    for msaa in [false, true] {
        r.set_msaa(msaa);
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for lit in LITS.map(Some).into_iter().chain([None]) {
                let spread = if lit.is_some() { 1.0 } else { SPREAD };
                let bare = shot(&mut r, lit, None, None, 0.0);
                for caster in casters {
                    let what = format!("{caster:?}, {lit:?}, hw {hw}, msaa {msaa}");
                    // The pair's left sheet is half as wide.
                    let place = |k: usize| match caster {
                        Caster::One(_) => column(k) * spread,
                        Caster::Pair => (column(k) * 0.5 - 1.1) * spread,
                    };
                    for (cutoff, first) in [(0.1, 26u8), (64.0 / 255.0, 64), (0.5, 128), (0.9, 230)]
                    {
                        let img = shot(&mut r, lit, Some(cutoff), Some(caster), 0.0);
                        for (k, a) in ALPHAS.iter().enumerate() {
                            assert_eq!(
                                dark(&img, &bare, place(k)),
                                *a >= first,
                                "{what}, cut at {cutoff}: under alpha {a}"
                            );
                        }
                        if caster == Caster::Pair {
                            for x in [0.4, 1.1, 1.8] {
                                assert!(dark(&img, &bare, x * spread), "{what}: the whole one");
                            }
                        }
                    }
                    // No cutoff: solid, as it has always been.
                    let img = shot(&mut r, lit, None, Some(caster), 0.0);
                    for k in 0..8 {
                        assert!(dark(&img, &bare, place(k)), "{what}: solid, column {k}");
                    }
                    // A scrolled texture's holes go with it: two columns a
                    // second, at one second.
                    let img = shot(&mut r, lit, Some(0.5), Some(caster), 0.25);
                    for k in 0..8 {
                        assert_eq!(
                            dark(&img, &bare, place(k)),
                            ALPHAS[(k + 2) % 8] >= 128,
                            "{what}: scrolled, column {k}"
                        );
                    }
                }
            }
        }
    }
}

/// A kept lamp map is drawn again when the holes of a still caster change:
/// its texture's pixels, the way it is sampled, the cutoff, the scroll, a
/// dynamic mesh's coordinates. Each frame is the one of a renderer that kept
/// nothing; the same again draws no face, nor does a change that cuts
/// nothing.
#[test]
fn a_kept_lamp_map_knows_the_holes_of_its_casters() {
    const CANVAS: SpriteId = SpriteId::from_path("runtime/holes");
    #[derive(Clone, Copy)]
    struct Leaf {
        texture: SpriteId,
        cutoff: Option<f32>,
        scroll: f32,
        clock: f32,
        filter: TexFilter,
        flags: DrawFlags,
        /// Drawn as a dynamic mesh, its `u` moved by this.
        dynamic: Option<f32>,
    }
    let _gpu = gpu();
    let native = || renderer(SimProfile::Native);
    let (Some(mut kept), Some(mut fresh)) = (native(), native()) else {
        return;
    };
    let shot = |r: &mut PcRenderer, lamp: &LocalLight, l: &Leaf| {
        let img = frame_from(r, &below(), |r| {
            torch(r, lamp);
            r.set_water(l.clock, &[]);
            floor(r);
            r.set_alpha_cutoff(l.cutoff);
            let p = ModelParams {
                texture: Some(l.texture),
                filter: l.filter,
                flags: l.flags,
                shadow: ShadowCast::Mesh,
                double_sided: true,
                uv_scroll: UvScroll::new(l.scroll, 0.0),
                ..ModelParams::DEFAULT
            };
            match l.dynamic {
                None => put(r, Way::Model, &flat(0.0), &p),
                Some(du) => {
                    let (mut v, i) = sheet();
                    v.iter_mut().for_each(|v| v.uv.x += du);
                    let mesh = DynamicMesh::new(&v, &i).textured(l.texture);
                    r.draw_mesh(&mesh, &flat(0.0), &p);
                }
            }
        });
        (img, r.frame_times().lamp_faces)
    };
    // Eight columns, the opaque ones by `bits`, on `w` texels.
    let columns = |w: u32, bits: u8| -> Vec<u8> {
        (0..w * 4)
            .flat_map(|k| {
                let on = bits >> (k % w * 8 / w) & 1 == 1;
                [40, 90, 220, if on { 255 } else { 0 }]
            })
            .collect()
    };
    let away = LocalLight::point(Vec3::new(60.0, 3.0, 0.0), Color::WHITE, 2.0);
    let mut version = 0;
    for hw in [true, false] {
        kept.set_hw_tnl(hw);
        fresh.set_hw_tnl(hw);
        let mut last = Vec::new();
        // `new`: the shadow changed. Then the same frame again.
        let mut step = |rs: [&mut PcRenderer; 2], what: &str, l: &Leaf, new: bool| {
            let [kept, fresh] = rs;
            let what = format!("{what}, hw {hw}");
            let (img, faces) = shot(kept, &TORCH, l);
            assert_eq!(faces > 0, new, "{what}: {faces} faces");
            shot(fresh, &away, l);
            let (want, faces) = shot(fresh, &TORCH, l);
            assert!(faces > 0 && img == want, "{what}: a stale map");
            assert_eq!(shot(kept, &TORCH, l).1, 0, "{what}: again");
            let was = std::mem::replace(&mut last, img);
            assert!(!new || was != last, "{what} changes nothing");
        };
        let mut write = |rs: [&mut PcRenderer; 2], w: u32, bits: u8| {
            version += 1;
            let rgba = columns(w, bits);
            let image = TextureImage {
                width: w,
                height: 4,
                rgba: &rgba,
            };
            for r in rs {
                r.write_texture(CANVAS, &image, version).unwrap();
            }
        };
        let mut l = Leaf {
            texture: CANVAS,
            cutoff: Some(0.5),
            scroll: 0.0,
            clock: 1.0,
            filter: TexFilter::Point,
            flags: DrawFlags::NONE,
            dynamic: None,
        };
        write([&mut kept, &mut fresh], 8, 0b0000_1111);
        step([&mut kept, &mut fresh], "first", &l, true);
        write([&mut kept, &mut fresh], 8, 0b0011_0101);
        step([&mut kept, &mut fresh], "written in place", &l, true);
        write([&mut kept, &mut fresh], 16, 0b1000_0110);
        step([&mut kept, &mut fresh], "another size", &l, true);
        l.scroll = 0.25;
        step([&mut kept, &mut fresh], "scrolled", &l, true);
        l.clock = 2.0;
        step([&mut kept, &mut fresh], "the clock", &l, true);
        l.flags = DrawFlags::CLAMP;
        step([&mut kept, &mut fresh], "clamped", &l, true);
        (l.scroll, l.flags) = (0.0, DrawFlags::NONE);
        step([&mut kept, &mut fresh], "still", &l, true);
        l.clock = 3.0;
        step([&mut kept, &mut fresh], "a clock nothing reads", &l, false);
        // A baked texture, and one loaded over it.
        l.texture = STRIP;
        step([&mut kept, &mut fresh], "another texture", &l, true);
        l.cutoff = Some(0.9);
        step([&mut kept, &mut fresh], "another cutoff", &l, true);
        l.filter = TexFilter::Bilinear;
        step([&mut kept, &mut fresh], "filtered", &l, true);
        let baked: Vec<u8> = (0..8 * 4)
            .flat_map(|k| [40, 90, 220, ALPHAS[7 - k % 8]])
            .collect();
        for r in [&mut kept, &mut fresh] {
            r.upload_sprite(STRIP, 8, 4, &baked);
        }
        step([&mut kept, &mut fresh], "loaded again", &l, true);
        for r in [&mut kept, &mut fresh] {
            r.set_mipmaps(false);
        }
        assert!(shot(&mut kept, &TORCH, &l).1 > 0, "sampled another way");
        for r in [&mut kept, &mut fresh] {
            r.set_mipmaps(true);
            upload(r);
        }
        // A dynamic mesh: the same triangles, other coordinates.
        l.filter = TexFilter::Point;
        l.dynamic = Some(0.0);
        step([&mut kept, &mut fresh], "dynamic", &l, true);
        l.dynamic = Some(0.25);
        step([&mut kept, &mut fresh], "its coordinates", &l, true);
        // Solid: no pixel or coordinate of it is in the map.
        l.cutoff = None;
        step([&mut kept, &mut fresh], "solid", &l, true);
        l.dynamic = Some(0.5);
        step(
            [&mut kept, &mut fresh],
            "a solid one's coordinates",
            &l,
            false,
        );
        (l.texture, l.dynamic) = (CANVAS, None);
        step([&mut kept, &mut fresh], "a solid model", &l, true);
        write([&mut kept, &mut fresh], 16, 0b0111_1001);
        step([&mut kept, &mut fresh], "a solid one's pixels", &l, false);
    }
}

/// Instanced copies cast as separate draws do, each by its own tint: one
/// that blends is not cut, so its shadow has no holes, beside one that has.
#[test]
fn a_copy_casts_by_its_own_tint() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let small = |x: f32| {
        Mat34::from_rotation_scale_translation(
            Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
            Vec3::new(0.4, 0.4, 0.4),
            Vec3::new(x, 3.0, 0.0),
        )
    };
    // (Where a copy's texture has its hole, off the copy's middle.)
    for (model, hole) in [(SHEET, 0.4), (PAIR, 0.64)] {
        for sun in [true, false] {
            let spread = if sun { 1.0 } else { SPREAD };
            let mut shot = |cast: bool| {
                frame_from(&mut r, &below(), |r| {
                    if sun {
                        r.set_light(&NOON);
                        r.set_shadows(Some(&SHADOWS));
                    } else {
                        torch(r, &TORCH);
                    }
                    floor(r);
                    r.set_alpha_cutoff(Some(0.5));
                    let p = ModelParams {
                        texture: Some(MASK),
                        double_sided: true,
                        shadow: if cast {
                            ShadowCast::Mesh
                        } else {
                            ShadowCast::None
                        },
                        ..ModelParams::DEFAULT
                    };
                    let veiled = Instance {
                        tint: Color::rgba(255, 255, 255, 128),
                        ..Instance::new(small(-1.4))
                    };
                    r.draw_model_instances(model, &[veiled, Instance::new(small(1.4))], &p);
                })
            };
            let (bare, img) = (shot(false), shot(true));
            let what = format!("{model:?}, sun {sun}");
            assert!(dark(&img, &bare, (hole - 1.4) * spread), "{what}: blended");
            assert!(!dark(&img, &bare, (hole + 1.4) * spread), "{what}: cut");
            assert!(dark(&img, &bare, (1.4 - 0.64) * spread), "{what}: kept");
        }
    }
}

/// Casters don't mix their cuts up: textures and cutoffs side by side in one
/// frame, a dynamic mesh with no holes before them. On both maps.
#[test]
fn each_caster_has_its_own_cut() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let small = |x: f32, z: f32| {
        Mat34::from_rotation_scale_translation(
            Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
            Vec3::new(0.4, 0.4, 0.4),
            Vec3::new(x, 3.0, z),
        )
    };
    for (hw, sun) in [(true, true), (false, true), (true, false), (false, false)] {
        r.set_hw_tnl(hw);
        let spread = if sun { 1.0 } else { SPREAD };
        let mut shot = |cast: bool| {
            frame_from(&mut r, &below(), |r| {
                if sun {
                    r.set_light(&NOON);
                    r.set_shadows(Some(&SHADOWS));
                } else {
                    torch(r, &TORCH);
                }
                floor(r);
                let shadow = if cast {
                    ShadowCast::Mesh
                } else {
                    ShadowCast::None
                };
                let p = ModelParams {
                    shadow,
                    double_sided: true,
                    ..strip()
                };
                let mask = ModelParams {
                    texture: Some(MASK),
                    ..p
                };
                let whole = ModelParams { texture: None, ..p };
                let way = Way::Dynamic;
                put(r, way, &small(0.0, 3.5), &whole);
                r.set_alpha_cutoff(Some(0.9));
                put(r, Way::Model, &small(-1.7, 0.0), &p);
                put(r, way, &small(0.0, 0.0), &mask);
                r.set_alpha_cutoff(Some(0.2));
                put(r, way, &small(1.7, 0.0), &p);
            })
        };
        let (img, bare) = (shot(true), shot(false));
        for (k, a) in ALPHAS.iter().enumerate() {
            let hidden = |x: f32| dark(&img, &bare, (column(k) * 0.4 + x) * spread);
            let what = format!("hw {hw}, sun {sun}, column {k}, alpha {a}");
            assert_eq!(hidden(-1.7), *a >= 230, "{what}: left");
            assert_eq!(hidden(0.0), k < 4, "{what}: the mask");
            assert_eq!(hidden(1.7), *a >= 51, "{what}: right");
        }
    }
}

/// A caster the camera has never seen casts its holes from its first frame:
/// nothing drew with its texture before the map needed it.
#[test]
fn a_caster_out_of_the_view_casts_its_holes() {
    let _gpu = gpu();
    let down = Camera3 {
        eye: Vec3::new(0.0, 2.5, -3.0),
        target: Vec3::ZERO,
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    };
    let high = Mat34::from_rotation_scale_translation(
        Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
        Vec3::new(0.5, 0.5, 0.5),
        Vec3::new(0.0, 6.0, 0.0),
    );
    for (hw, sun) in [(true, true), (false, true), (true, false), (false, false)] {
        let Some(mut r) = renderer(SimProfile::Native) else {
            return;
        };
        r.set_hw_tnl(hw);
        let mut shot = |cast: bool| {
            frame_from(&mut r, &down, |r| {
                if sun {
                    r.set_light(&NOON);
                    r.set_shadows(Some(&SHADOWS));
                } else {
                    torch(r, &TORCH);
                }
                floor(r);
                r.set_alpha_cutoff(Some(0.5));
                let p = ModelParams {
                    shadow: ShadowCast::Mesh,
                    double_sided: true,
                    ..strip()
                };
                if cast {
                    put(r, Way::Model, &high, &p);
                }
            })
        };
        let (bare, img) = (shot(false), shot(true));
        // (The lamp stands at 9 m: three times as wide as the sheet.)
        let spread = if sun { 0.5 } else { 1.5 };
        for (k, a) in ALPHAS.iter().enumerate() {
            let q = project(&down, Vec3::new(column(k) * spread, 0.0, 0.2));
            let hidden = px(&bare, q)[0] as i32 - px(&img, q)[0] as i32 > 20;
            assert_eq!(hidden, *a >= 128, "hw {hw}, sun {sun}, alpha {a}");
        }
    }
}

/// `blob` wound the other way: what is drawn of it is its back faces, seen
/// by a renderer that knows nothing of them.
fn inside_out(blob: &[u8]) -> Vec<u8> {
    let mesh = trino_core::Mesh::from_tmdl(blob).unwrap();
    let v: Vec<DynVertex> = (0..mesh.vertex_count)
        .map(|i| DynVertex::new(mesh.position(i), mesh.normal(i), mesh.color(i)))
        .collect();
    let i: Vec<u16> = (0..mesh.index_count / 3)
        .flat_map(|t| [t * 3, t * 3 + 2, t * 3 + 1].map(|k| mesh.index(k)))
        .collect();
    self::blob(&v, &i)
}

fn drawn(img: &[u8]) -> usize {
    let back = [BACK.r, BACK.g, BACK.b, 255];
    img.as_chunks::<4>()
        .0
        .iter()
        .filter(|p| **p != back)
        .count()
}

/// The back faces alone, under matrices that mirror and don't: the picture of
/// the same mesh wound the other way, on both paths, in every light and
/// shading, as models, instances and dynamic meshes.
#[test]
fn only_the_back_faces_whatever_the_matrix_mirrors() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let turn = Vec3::new(0.3, 0.7, -0.2);
    let m = |s: [f32; 3]| {
        let s = Vec3::new(s[0], s[1], s[2]);
        Mat34::from_rotation_scale_translation(turn, s, Vec3::new(0.1, 0.2, -1.6))
    };
    let matrices = [
        ("plain", m([1.0, 1.0, 1.0])),
        ("mirrored x", m([-1.0, 1.0, 1.0])),
        ("mirrored xyz", m([-1.0, -1.0, -1.0])),
        ("mirrored on two", m([-1.0, 1.0, -1.0])),
        ("stretched", m([1.0, 1.7, 0.8])),
        ("mirrored and stretched", m([1.0, -1.7, 0.8])),
    ];
    let shapes = [
        prim(
            Shape::Sphere { radius: 0.7 },
            [210, 120, 80, 255],
            Pivot::Center,
        ),
        prim(
            Shape::Ramp {
                size: [1.2, 0.9, 1.4],
            },
            [120, 190, 140, 255],
            Pivot::Center,
        ),
    ];
    for (shape, blob) in shapes.iter().enumerate() {
        r.upload_mesh(OWN, blob.clone());
        r.upload_mesh(ModelId(51), inside_out(blob));
        let mesh = trino_core::Mesh::from_tmdl(blob).unwrap();
        let v: Vec<DynVertex> = (0..mesh.vertex_count)
            .map(|i| DynVertex::new(mesh.position(i), mesh.normal(i), mesh.color(i)))
            .collect();
        let i: Vec<u16> = (0..mesh.index_count).map(|k| mesh.index(k)).collect();
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for lit in LITS {
                for shading in [Shading::Gouraud, Shading::Flat] {
                    for (name, m) in &matrices {
                        let what = format!("shape {shape}, {name}, {lit:?}, {shading:?}, hw {hw}");
                        let p = ModelParams {
                            shading,
                            ..ModelParams::DEFAULT
                        };
                        let mut shot = |behind: bool, way: Option<Way>, p: &ModelParams| {
                            frame(&mut r, |r| {
                                light(r, lit, &DEFAULT_LIGHT);
                                r.set_back_faces(behind);
                                match way {
                                    // (The reference.)
                                    None => {
                                        r.draw_model_matrix(ModelId(51), m, Material::VertexLit, p)
                                    }
                                    Some(Way::Model) => {
                                        r.draw_model_matrix(OWN, m, Material::VertexLit, p)
                                    }
                                    Some(Way::Instance) => {
                                        r.draw_model_instances(OWN, &[Instance::new(*m)], p)
                                    }
                                    Some(Way::Dynamic) => {
                                        r.draw_mesh(&DynamicMesh::new(&v, &i), m, p)
                                    }
                                }
                            })
                        };
                        let want = shot(false, None, &p);
                        assert!(drawn(&want) > 3000, "{what}: the reference shows");
                        let front = shot(false, Some(Way::Model), &p);
                        let d = tnl_oracle::diff(W, H, front.clone(), want.clone(), 0);
                        assert!(d.mean > 0.4, "{what}: the two sides differ, {d}");
                        for way in WAYS {
                            let got = shot(true, Some(way), &p);
                            let d = tnl_oracle::diff(W, H, got, want.clone(), 0);
                            assert!(
                                d.mean <= 0.02 && d.far_share <= 5e-4,
                                "{way:?}: {what}: {d}"
                            );
                        }
                        // A draw of both sides stays one of both.
                        let both = ModelParams {
                            double_sided: true,
                            ..p
                        };
                        assert!(
                            shot(true, Some(Way::Model), &both)
                                == shot(false, Some(Way::Model), &both),
                            "{what}: double sided"
                        );
                    }
                }
            }
        }
    }
}

/// `ball` grown a little and drawn from behind in black: its outline, and
/// nothing over the ball itself, mirrored or not.
fn outlined(r: &mut PcRenderer, model: ModelId, at: Vec3, scale: Vec3, p: &ModelParams) {
    let turn = Vec3::new(0.2, 0.5, 0.0);
    let m = |s: Vec3| Mat34::from_rotation_scale_translation(turn, s, at);
    r.draw_model_matrix(model, &m(scale), Material::VertexLit, p);
    r.set_back_faces(true);
    let ink = paint(Color::rgb(20, 16, 24));
    r.draw_model_matrix(model, &m(scale * 1.1), Material::VertexLit, &ink);
    r.set_back_faces(false);
}

#[test]
fn an_inverted_hull_outlines_a_model_and_its_mirror_image() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    // (The ink times the ball's own color.)
    let ink = |c: [u8; 3]| c == [16, 7, 7];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for s in [
            Vec3::ONE,
            Vec3::new(-1.0, 1.0, 1.0),
            Vec3::new(-1.0, -1.0, -1.0),
        ] {
            let what = format!("scale {s:?}, hw {hw}");
            let img = frame(&mut r, |r| {
                outlined(r, BALL, Vec3::ZERO, s, &ModelParams::DEFAULT)
            });
            let cam = front();
            assert!(!ink(px(&img, (W / 2, H / 2))), "{what}: over the ball");
            // Half way between the ball's silhouette (a 24-sided one) and
            // the hull's.
            let ring = 0.733 / (1.0f32 - (0.733f32 / 5.0).powi(2)).sqrt();
            for k in 0..12 {
                let a = k as f32 * std::f32::consts::FRAC_PI_6;
                let q = project(&cam, Vec3::new(a.cos() * ring, a.sin() * ring, 0.0));
                assert!(ink(px(&img, q)), "{what}: the outline at {k}, {q:?}");
            }
            let dark = img
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| ink([p[0], p[1], p[2]]));
            let (dark, all) = (dark.count(), drawn(&img));
            assert!(dark * 3 < all, "{what}: {dark} of {all} pixels are outline");
        }
    }
}

/// `dst · (src·a + 1 − a)` on encoded values, by hand and as the core says
/// it, for every way a draw arrives and both paths; and in linear light under
/// `LinearBlend`.
#[test]
fn a_multiply_draw_multiplies_what_is_behind_it() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let stains = [
        Color::rgb(255, 255, 255),
        Color::rgb(0, 0, 0),
        Color::rgb(90, 160, 240),
        Color::rgba(90, 160, 240, 128),
        Color::rgba(200, 20, 90, 60),
        Color::rgba(0, 0, 0, 0),
    ];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for (scene, copies) in [(false, false), (true, false), (true, true)] {
            r.set_linear_blend_copies(copies);
            for way in WAYS {
                for veiled in [false, true] {
                    for c in stains {
                        let what = format!(
                            "{way:?}, hw {hw}, linear {scene}, copies {copies}, veil {veiled}, {c:?}"
                        );
                        let img = frame(&mut r, |r| {
                            r.set_linear_blend(Some(&LinearBlend {
                                scene,
                                ..LinearBlend::OFF
                            }));
                            let p = ModelParams {
                                blend: Blend::Multiply,
                                texture: veiled.then_some(VEIL),
                                ..paint(c)
                            };
                            put(r, way, &at(0.0, 0.0, 0.0), &p);
                        });
                        let a = c.a as f32 / 255.0 * if veiled { 128.0 / 255.0 } else { 1.0 };
                        let by_hand = if scene {
                            // Each channel decoded, multiplied and encoded.
                            let dec = |v: f32| {
                                let v = v / 255.0;
                                if v <= 0.04045 {
                                    v / 12.92
                                } else {
                                    ((v + 0.055) / 1.055).powf(2.4)
                                }
                            };
                            let enc = |v: f32| {
                                255.0
                                    * if v <= 0.0031308 {
                                        v * 12.92
                                    } else {
                                        1.055 * v.powf(1.0 / 2.4) - 0.055
                                    }
                            };
                            let (d, s) = (rgb(BACK), rgb(c));
                            [0, 1, 2].map(|k| enc(dec(d[k]) * (dec(s[k]) * a + 1.0 - a)))
                        } else {
                            times(rgb(BACK), rgb(c), a)
                        };
                        let got = px(&img, (W / 2, H / 2));
                        close(&what, got, by_hand, 1.5);
                        if !veiled {
                            let core = if scene {
                                trino_core::lit::multiply(BACK, c)
                            } else {
                                trino_core::surface::multiply_encoded(BACK, c)
                            };
                            close(&format!("{what}: the core"), got, rgb(core), 1.5);
                        }
                    }
                }
            }
        }
        r.set_linear_blend_copies(false);
    }
}

/// A lit multiply draw multiplies by the color it is lit to, on the three
/// tiers; and the fog takes that to white, never to the fog's color.
#[test]
fn the_fog_takes_a_multiply_draw_to_white() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let mist = Color::rgb(90, 220, 40);
    let foggy = |near: f32, far: f32| Light {
        fog: Fog {
            near,
            far,
            color: mist,
        },
        ..DEFAULT_LIGHT
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for lit in LITS {
            for shading in [Shading::Gouraud, Shading::Unlit] {
                for tint in [Color::rgb(90, 160, 240), Color::rgba(90, 160, 240, 128)] {
                    let mut shot = |sun: &Light, tint: Color, blend: Blend| {
                        let img = frame(&mut r, |r| {
                            light(r, lit, sun);
                            let p = ModelParams {
                                blend,
                                shading,
                                ..ModelParams::tinted(tint)
                            };
                            put(r, Way::Model, &at(0.0, 0.0, 0.0), &p);
                        });
                        px(&img, (W / 2, H / 2))
                    };
                    let what = format!("{lit:?}, {shading:?}, {tint:?}, hw {hw}");
                    let a = tint.a as f32 / 255.0;
                    // The color it is lit to: an opaque draw's.
                    let solid = Color::rgb(tint.r, tint.g, tint.b);
                    let own = shot(&DEFAULT_LIGHT, solid, Blend::Alpha).map(|v| v as f32);
                    let clear = shot(&DEFAULT_LIGHT, tint, Blend::Multiply);
                    close(&what, clear, times(rgb(BACK), own, a), 2.0);
                    // All fog, at 5 m: nothing is left of it, and nothing of
                    // the fog's own color.
                    let gone = shot(&foggy(1.0, 4.0), tint, Blend::Multiply);
                    close(&format!("{what}: gone"), gone, rgb(BACK), 1.0);
                    // Half way (the middle of the sheet is 5 m away).
                    let half = shot(&foggy(3.0, 7.0), tint, Blend::Multiply);
                    let linear = matches!(lit, Lit::Linear | Lit::Marked);
                    let want = if linear && shading != Shading::Unlit {
                        // Fogged in linear light, as every draw of the tier.
                        own.map(|v| {
                            let l = trino_core::post::decode(v / 255.0);
                            trino_core::post::encode(l + (1.0 - l) * 0.5) * 255.0
                        })
                    } else {
                        own.map(|v| v + (255.0 - v) * 0.5)
                    };
                    close(
                        &format!("{what}: half"),
                        half,
                        times(rgb(BACK), want, a),
                        2.0,
                    );
                }
            }
        }
    }
}

/// It is one of the translucent draws: sorted with them by the game's order,
/// then by distance, whichever path each took; tested against the depth and
/// never written to it.
#[test]
fn a_multiply_draw_takes_its_place_among_the_translucent_ones() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let milk = Color::rgba(240, 240, 240, 153);
    let ink = Color::rgb(60, 120, 200);
    let over = |d: [f32; 3]| [0, 1, 2].map(|k| 240.0 * 0.6 + d[k] * 0.4);
    let stain = ModelParams {
        blend: Blend::Multiply,
        ..paint(ink)
    };
    // (A white texture that blends, not a mask: the CPU path's.)
    r.upload_sprite(SpriteId(40), 4, 4, &[255, 255, 255, 230].repeat(16));
    let camera = |x: f32| Camera3 {
        eye: Vec3::new(x, 0.0, -5.0),
        ..front()
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for veiled in [false, true] {
            let what = format!("hw {hw}, veiled {veiled}");
            let glass = ModelParams {
                texture: veiled.then_some(SpriteId(40)),
                ..paint(Color::rgba(240, 240, 240, if veiled { 170 } else { 153 }))
            };
            assert_eq!(milk.a, 153);
            let mut shot = |zs: f32, os: i8, zg: f32, og: i8, x: f32| {
                let img = frame_from(&mut r, &camera(x), |r| {
                    put(r, Way::Model, &at(0.0, 0.0, zs), &stain.with_order(os));
                    put(r, Way::Model, &at(0.0, 0.0, zg), &glass.with_order(og));
                });
                px(&img, (W / 2, H / 2))
            };
            let under = over(times(rgb(BACK), rgb(ink), 1.0));
            let last = times(over(rgb(BACK)), rgb(ink), 1.0);
            for x in [-1.5, 0.0, 1.5] {
                close(&what, shot(0.5, 0, -0.5, 0, x), under, 2.0);
                close(&what, shot(-0.5, 0, 0.5, 0, x), last, 2.0);
                close(&what, shot(0.5, 1, -0.5, 0, x), last, 2.0);
                close(&what, shot(-0.5, 0, 0.5, 1, x), under, 2.0);
            }
        }
        // Behind an opaque draw it is hidden; and hides nothing itself.
        let wall = paint(Color::rgb(9, 200, 7));
        for (zs, first) in [(1.0, true), (1.0, false)] {
            let img = frame(&mut r, |r| {
                if first {
                    put(r, Way::Model, &at(0.0, 0.0, zs), &stain);
                }
                put(r, Way::Model, &at(0.0, 0.0, 0.0), &wall);
                if !first {
                    put(r, Way::Model, &at(0.0, 0.0, zs), &stain);
                }
            });
            assert_eq!(px(&img, (W / 2, H / 2)), [9, 200, 7], "hw {hw}: hidden");
        }
        let img = frame(&mut r, |r| {
            put(r, Way::Model, &at(0.0, 0.0, 0.0), &stain);
            put(r, Way::Model, &at(0.0, 0.0, 1.0), &wall);
        });
        let want = times([9.0, 200.0, 7.0], rgb(ink), 1.0);
        close("no depth", px(&img, (W / 2, H / 2)), want, 1.5);
    }
}

/// Everything of this file in one frame, twice over: the same under a post
/// stack that changes nothing (its scene is a float target, with pipelines of
/// its own), under MSAA away from edges, and on the other T&L path. A bright
/// emissive never makes a multiply draw brighten.
fn all_modes(r: &mut PcRenderer, lit: Lit) {
    light(r, lit, &DEFAULT_LIGHT);
    let tiles = ModelParams {
        texture: Some(TILES),
        ..ModelParams::DEFAULT
    };
    put(r, Way::Model, &at(0.0, 0.0, 2.0), &tiles);
    r.set_alpha_cutoff(Some(0.35));
    let mut leaf = strip();
    leaf.texture = Some(LEAF);
    // (On a marked lamp's map, the only one here.)
    leaf.shadow = ShadowCast::Mesh;
    let s = |x: f32, y: f32, z: f32, k: f32| {
        Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::new(k, k, k), Vec3::new(x, y, z))
    };
    put(r, Way::Model, &s(-1.6, 0.8, 0.0, 0.4), &leaf);
    put(r, Way::Dynamic, &s(-1.6, -0.9, 0.0, 0.4), &leaf);
    r.set_alpha_cutoff(None);
    outlined(
        r,
        BALL,
        Vec3::new(0.2, 0.9, 0.0),
        Vec3::new(-1.0, 1.0, 1.0),
        &ModelParams::DEFAULT,
    );
    let stain = ModelParams {
        blend: Blend::Multiply,
        ..ModelParams::tinted(Color::rgba(120, 200, 230, 200))
    };
    put(r, Way::Model, &s(1.7, 0.8, -0.5, 0.4), &stain);
    let bright = ModelParams {
        emissive: Color::rgb(255, 255, 255),
        emissive_strength: EmissiveStrength::new(12.0),
        ..stain
    };
    put(r, Way::Model, &s(1.7, -0.9, -0.5, 0.4), &bright);
    let veiled = ModelParams {
        texture: Some(VEIL),
        ..stain
    };
    put(r, Way::Model, &s(0.1, -0.9, -0.5, 0.4), &veiled);
}

#[test]
fn every_kind_of_target_draws_the_same_modes() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    for lit in LITS {
        for scene in [false, true] {
            let blend = LinearBlend {
                scene,
                ..LinearBlend::OFF
            };
            let mut shot = |hw: bool, msaa: bool, post: bool| {
                r.set_hw_tnl(hw);
                r.set_msaa(msaa);
                frame(&mut r, |r| {
                    r.set_linear_blend(Some(&blend));
                    r.set_post(post.then_some(&PostSettings::DEFAULT));
                    all_modes(r, lit);
                })
            };
            let want = shot(true, false, false);
            assert!(drawn(&want) > 20_000);
            // The bright one: no channel past the tiles it covers.
            let at = project(&front(), Vec3::new(1.7, -0.9, -0.5));
            let tile = px(&want, at);
            assert!(
                tile.iter().zip([240, 236, 220]).all(|(&v, t)| v <= t),
                "{lit:?}, linear {scene}: {tile:?}"
            );
            for (hw, msaa, post) in [
                (false, false, false),
                (true, false, true),
                (false, false, true),
                (true, true, false),
                (false, true, false),
                (true, true, true),
                (false, true, true),
            ] {
                let got = shot(hw, msaa, post);
                let d = tnl_oracle::diff(W, H, got, want.clone(), 0);
                // (Antialiased edges are other pixels.)
                let (mean, far) = if msaa { (1.6, 0.06) } else { (0.35, 0.004) };
                assert!(
                    d.mean <= mean && d.far_share <= far,
                    "{lit:?}, linear {scene}: hw {hw}, msaa {msaa}, post {post}: {d}"
                );
            }
        }
    }
}

/// Without linear light a mark is nothing: the modes draw the same bytes.
#[test]
fn a_marked_lamp_changes_nothing_without_linear_light() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut shot = |marks: &[LightShadow]| {
            frame(&mut r, |r| {
                r.set_light_shadows(marks);
                all_modes(r, Lit::Lamp);
            })
        };
        assert!(shot(&[LightShadow::of(&LAMP)]) == shot(&[]), "hw {hw}");
    }
    // With it, the leaves shade the tiles behind them.
    let mut shot = |on: bool| {
        frame(&mut r, |r| {
            all_modes(r, Lit::Marked);
            if !on {
                r.set_light_shadows(&[]);
            }
        })
    };
    assert!(shot(true) != shot(false));
}

/// Asking for nothing is the frame as it was, and a frame leaves nothing to
/// the next one.
#[test]
fn a_frame_without_the_modes_is_the_same_frame() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let scene = |r: &mut PcRenderer, ask: bool| {
        frame(r, |r| {
            if ask {
                r.set_alpha_cutoff(None);
                r.set_back_faces(false);
            }
            put(r, Way::Model, &at(0.0, 0.0, 0.5), &strip());
            let mut mask = strip();
            mask.texture = Some(MASK);
            put(r, Way::Instance, &at(1.0, 0.5, 0.0), &mask);
            let m = at(-1.0, 0.0, -1.0);
            r.draw_model_matrix(WEDGE, &m, Material::VertexLit, &ModelParams::DEFAULT);
        })
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let before = scene(&mut r, false);
        frame(&mut r, |r| {
            all_modes(r, Lit::Sun);
            r.set_alpha_cutoff(Some(0.9));
            r.set_back_faces(true);
        });
        assert!(
            scene(&mut r, false) == before,
            "hw {hw}: after a frame of it"
        );
        assert!(scene(&mut r, true) == before, "hw {hw}: asked for nothing");
    }
}

/// The console profiles have none of it: they cut, cull and blend as their
/// console does, a multiply draw as one of `Blend::Alpha`.
#[test]
fn the_console_profiles_ignore_the_modes() {
    let _gpu = gpu();
    for (profile, caps) in [(SimProfile::N64, Caps::N64), (SimProfile::N3ds, Caps::N3DS)] {
        assert!(!caps.draw_modes);
        let Some(mut r) = renderer(profile) else {
            return;
        };
        assert!(!r.caps().draw_modes);
        let mut shot = |on: bool| {
            frame(&mut r, |r| {
                if on {
                    r.set_alpha_cutoff(Some(0.9));
                    r.set_back_faces(true);
                }
                put(r, Way::Model, &at(0.0, 0.0, 0.5), &strip());
                let m = at(-1.0, 0.0, -1.0);
                r.draw_model_matrix(WEDGE, &m, Material::VertexLit, &ModelParams::DEFAULT);
                let p = ModelParams {
                    blend: if on { Blend::Multiply } else { Blend::Alpha },
                    ..ModelParams::tinted(Color::rgba(90, 160, 240, 128))
                };
                put(r, Way::Model, &at(1.5, 0.0, -0.5), &p);
            })
        };
        assert!(shot(true) == shot(false), "{profile:?}");
    }
    const { assert!(Caps::PC.draw_modes && Caps::WEB.draw_modes) };
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn write_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// `draw` against `tests/golden/pc/<name>.png` on the GPU path (blessed by
/// `cargo xtask test --bless`), and the CPU path against that.
fn golden(r: &mut PcRenderer, name: &str, draw: impl Fn(&mut PcRenderer) -> Vec<u8>) {
    let d = tnl_oracle::compare(r, &draw).expect("the native profile");
    let (w, h, both) = d.side_by_side();
    write_png(
        &root().join(format!("target/evidence/draw-modes/{name}-paths.png")),
        w,
        h,
        &both,
    );
    d.assert_within(name);
    assert!(d.gpu_draws > 0, "{name}: on the GPU");
    let path = root().join(format!("tests/golden/pc/{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() {
        write_png(&path, W, H, &d.gpu);
        eprintln!("blessed golden: {}", path.display());
        return;
    }
    let file = std::fs::File::open(&path).expect("the golden: run with TRINO_BLESS=1");
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut want = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut want).unwrap();
    let diff = tnl_oracle::diff(W, H, d.gpu.clone(), want, 0);
    if diff.mean > 0.2 || diff.far_share > 0.002 {
        let actual = root().join(format!("tests/golden/pc/actual/{name}.png"));
        write_png(&actual, W, H, &d.gpu);
        panic!("{name}: {diff} (see {})", actual.display());
    }
}

const SUN: Light = Light {
    dir: Vec3::new(0.5, -0.8, 0.45),
    ambient: 0.4,
    fog: Fog::NONE,
    ..Light::DEFAULT
};

const YARD: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 2.9, -5.4),
    target: Vec3::new(0.0, 0.75, 0.4),
    fov_y: 50.0 * core::f32::consts::PI / 180.0,
    ..Camera3::DEFAULT
};

/// Three trees with soft-edged leaves cut at 0.15, 0.5 and 0.85, their
/// shadows cut alike.
#[test]
fn golden_of_the_alpha_cutoff() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    golden(&mut r, "draw_modes_cutoff", |r| {
        frame_from(r, &YARD, |r| {
            r.set_light(&SUN);
            r.set_shadows(Some(&ShadowSettings {
                distance: 14.0,
                ..ShadowSettings::DEFAULT
            }));
            let plain = ModelParams::DEFAULT;
            r.draw_model_matrix(FLOOR, &at(0.0, 0.0, 0.0), Material::VertexLit, &plain);
            for (x, cutoff) in [(-2.1, 0.15), (0.0, 0.5), (2.1, 0.85)] {
                r.set_alpha_cutoff(Some(cutoff));
                let p = ModelParams {
                    shadow: ShadowCast::Mesh,
                    double_sided: true,
                    ..ModelParams::DEFAULT
                };
                let surfaces = [None, Some(LEAF)]
                    .map(|texture| SubmeshSurface::of(&ModelParams { texture, ..p }));
                r.draw_model_submeshes(TREE, &at(x, 0.0, 0.0), Material::VertexLit, &p, &surfaces);
            }
        })
    });
}

/// Inverted hulls: a ball, the same mirrored on one axis and on three, and a
/// wedge with its mirror image; the last ball shows its back faces alone.
#[test]
fn golden_of_the_back_faces() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    golden(&mut r, "draw_modes_back_faces", |r| {
        frame(r, |r| {
            r.set_light(&SUN);
            let p = ModelParams::DEFAULT;
            let one = Vec3::ONE;
            let (x, xyz) = (Vec3::new(-1.0, 1.0, 1.0), Vec3::new(-1.0, -1.0, -1.0));
            outlined(r, BALL, Vec3::new(-2.1, 1.1, 0.0), one, &p);
            outlined(r, BALL, Vec3::new(0.0, 1.1, 0.0), x, &p);
            outlined(r, WEDGE, Vec3::new(-2.1, -1.0, 0.0), one, &p);
            outlined(r, WEDGE, Vec3::new(0.0, -1.0, 0.0), x, &p);
            outlined(r, WEDGE, Vec3::new(2.1, 1.1, 0.0), xyz, &p);
            r.set_back_faces(true);
            r.draw_model_matrix(BALL, &at(2.1, -1.0, 0.0), Material::VertexLit, &p);
        })
    });
}

/// Stains over a tiled floor: opaque ones and fading ones, one over another,
/// a run of them into the fog, which leaves the floor its own fog.
#[test]
fn golden_of_the_multiply_blend() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    golden(&mut r, "draw_modes_multiply", |r| {
        frame_from(r, &YARD, |r| {
            r.set_light(&Light {
                fog: Fog {
                    near: 5.0,
                    far: 12.0,
                    color: Color::rgb(170, 190, 210),
                },
                ..SUN
            });
            let laid = |x: f32, y: f32, z: f32, k: f32| {
                Mat34::from_rotation_scale_translation(
                    Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
                    Vec3::new(k, k, k),
                    Vec3::new(x, y, z),
                )
            };
            let tiles = ModelParams {
                texture: Some(TILES),
                double_sided: true,
                ..ModelParams::DEFAULT
            };
            for z in 0..4 {
                for x in -2..3 {
                    let m = laid(x as f32 * 4.0, 0.0, z as f32 * 4.0 - 2.0, 1.0);
                    r.draw_model_matrix(SHEET, &m, Material::VertexLit, &tiles);
                }
            }
            let stain = |c: Color| ModelParams {
                blend: Blend::Multiply,
                double_sided: true,
                ..paint(c)
            };
            for (x, c) in [
                (-1.6, Color::rgb(240, 90, 80)),
                (0.0, Color::rgba(70, 150, 240, 170)),
                (1.6, Color::rgb(250, 220, 60)),
            ] {
                for z in 0..5 {
                    let m = laid(x + 0.3 * z as f32, 0.02, z as f32 * 2.2 - 1.5, 0.24);
                    r.draw_model_matrix(SHEET, &m, Material::VertexLit, &stain(c));
                    let m = laid(x + 0.3 * z as f32 + 0.5, 0.04, z as f32 * 2.2 - 1.0, 0.24);
                    r.draw_model_matrix(SHEET, &m, Material::VertexLit, &stain(c));
                }
            }
            // One with a texture that blends: the CPU path's.
            let mut leaf = stain(Color::rgb(90, 90, 110));
            leaf.texture = Some(LEAF);
            let m = laid(-0.6, 0.06, -2.4, 0.3);
            r.draw_model_matrix(SHEET, &m, Material::VertexLit, &leaf);
        })
    });
}
