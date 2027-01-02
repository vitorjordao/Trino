//! Surface layers 2 (issue #188) on the PC renderer, on both T&L paths: the
//! fourth slot reads what `trino_core::layers::shade4` says; a slot seen from
//! above or from three sides is the slot on UVs that follow the world; below
//! the waterline a wall darkens. Goldens `tests/golden/pc/layers2_*`.
//! GPU-gated like the goldens.

#[path = "common/surface_ref.rs"]
mod surface_ref;

use surface_ref::{Hit, Panel, Picture, RefScene, decoded};

use std::path::PathBuf;

use trino_core::layers::{self, LayerBlend, SurfaceLayer, SurfaceLayers, Texel};
use trino_core::lit::{Ambient, LinearLight};
use trino_core::math3d;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::surface_set as set;
use trino_core::{
    Color, DynVertex, DynamicMesh, Light, Mat34, Material, ModelId, ModelParams, Renderer,
    SpriteId, Surface, TexFilter, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const WALL: ModelId = ModelId(71);
/// The same wall with UVs that follow the world, metres per repeat.
const MAPPED: ModelId = ModelId(72);
const WHITE: SpriteId = SpriteId(81);
const PICTURE: SpriteId = SpriteId(82);
const GREEN: SpriteId = SpriteId(83);
const SIDE: u32 = 16;
const W: u32 = 320;
const H: u32 = 180;
const CLEAR: Color = Color::rgb(30, 40, 60);
const GREEN_RGBA: [u8; 4] = [40, 160, 70, 255];
/// The light that leaves a surface its own color.
const EVEN: Light = Light {
    ambient: 1.0,
    ..DEFAULT_LIGHT
};

fn picture() -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|i| {
            let (x, y) = (i % SIDE, i / SIDE);
            let v = |k: u32| (60 + 150 * (k % SIDE) / SIDE) as u8;
            [v(x * 3), v(y * 5), v(x + y), 255]
        })
        .collect()
}

/// An 8 × 4 m wall at z = 0, facing the camera (−z); `uv` of a corner's
/// (x, y).
fn wall(uv: impl Fn(f32, f32) -> Vec2, color: Color) -> Vec<u8> {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v: Vec<DynVertex> = [(-4.0, 0.0), (4.0, 0.0), (-4.0, 4.0), (4.0, 4.0)]
        .iter()
        .map(|&(x, y)| DynVertex {
            uv: uv(x, y),
            ..DynVertex::new(Vec3::new(x, y, 0.0), n, color)
        })
        .collect();
    let mesh = DynamicMesh::new(&v, &[0, 2, 1, 1, 2, 3]).textured(WHITE);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut blob), Ok(blob.len()));
    blob
}

/// `(UV wall's u, v)` for one repeat every 2 m, as a projected slot reads a
/// wall that faces −z.
fn world_uv(x: f32, y: f32) -> Vec2 {
    Vec2::new(x / 2.0, -y / 2.0)
}

/// One GPU test at a time, and Mesa's software filter exact (CI's Linux).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let held = GPU.lock().unwrap_or_else(|e| e.into_inner());
    surface_ref::exact_filters();
    held
}

fn renderer() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(W, H);
            r.upload_sprite_mipmapped(WHITE, SIDE, SIDE, &[255; (SIDE * SIDE * 4) as usize]);
            r.upload_sprite_mipmapped(PICTURE, SIDE, SIDE, &picture());
            let green: Vec<u8> = (0..SIDE * SIDE).flat_map(|_| GREEN_RGBA).collect();
            r.upload_sprite_mipmapped(GREEN, SIDE, SIDE, &green);
            r.upload_mesh(WALL, wall(|_, _| Vec2::new(0.0, 0.0), Color::WHITE));
            r.upload_mesh(MAPPED, wall(world_uv, Color::WHITE));
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn frame(r: &mut PcRenderer, model: ModelId, set: &SurfaceLayers, line: Option<f32>) -> Vec<u8> {
    r.begin_frame(CLEAR);
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 2.0, -6.0),
        target: Vec3::new(0.0, 2.0, 0.0),
        fov_y: 55f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&EVEN);
    r.set_waterline(line);
    let layers = r.surface_layers(set);
    let params = ModelParams {
        filter: TexFilter::Bilinear,
        double_sided: true,
        layers,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(model, &Mat34::IDENTITY, Material::VertexLit, &params);
    r.end_frame();
    r.read_offscreen()
}

/// The pixel of the wall's point (x, y).
fn pixel(px: &[u8], x: f32, y: f32) -> [u8; 3] {
    let focal = H as f32 * 0.5 / (55f32.to_radians() * 0.5).tan();
    let sx = (W as f32 * 0.5 + x * focal / 6.0) as u32;
    let sy = (H as f32 * 0.5 - (y - 2.0) * focal / 6.0) as u32;
    let i = ((sy * W + sx) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

fn far(a: &[u8], b: &[u8], by: u8) -> usize {
    (a.as_chunks::<4>().0.iter())
        .zip(b.as_chunks::<4>().0)
        .filter(|(p, q)| (0..3).any(|k| p[k].abs_diff(q[k]) > by))
        .count()
}

/// Compare with `tests/golden/pc/<name>.png` (or bless it).
fn golden(frame: &[u8], name: &str) {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/golden/pc/{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() {
        let mut e = png::Encoder::new(std::fs::File::create(&path).unwrap(), W, H);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(frame).unwrap();
    }
    let file = std::fs::File::open(&path).expect("the golden (TRINO_BLESS=1 writes it)");
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .expect("a PNG");
    let mut want = vec![0; reader.output_buffer_size().expect("its size")];
    reader.next_frame(&mut want).expect("its pixels");
    let off = far(frame, &want, 2);
    assert!(off <= 60, "{name}: {off} pixels off the golden");
}

#[test]
fn the_fourth_slot_reads_the_reference() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let fourth = SurfaceLayer::new(GREEN, 1.0, LayerBlend::Multiply);
    let set = SurfaceLayers::painted().with(3, fourth);
    // The vertex alpha weighs it, and is no opacity then.
    r.upload_mesh(
        WALL,
        wall(|_, _| Vec2::new(0.0, 0.0), Color::rgba(0, 0, 0, 128)),
    );
    let white = Texel::new(1.0, 1.0, 1.0, 1.0);
    let green = Texel::from_bytes(GREEN_RGBA);
    let want = layers::shade4(
        &set,
        white,
        white,
        white,
        [0.0, 0.0, 0.0, 128.0 / 255.0],
        [white, white, white, green],
    );
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let got = pixel(&frame(&mut r, WALL, &set, None), 0.0, 2.0);
        for k in 0..3 {
            let want = want.rgb[k] * 255.0;
            assert!(
                (f32::from(got[k]) - want).abs() <= 2.0,
                "hw {hw}: {got:?} vs {want}"
            );
        }
    }
}

#[test]
fn a_projected_slot_is_a_slot_on_the_worlds_uvs() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let picture = SurfaceLayer::new(PICTURE, 1.0, LayerBlend::Multiply);
    let mapped = SurfaceLayers::painted().with(0, picture);
    // (Painted by white vertices: the weights are 1.)
    let triplanar = SurfaceLayers::painted().with(0, picture.triplanar(2.0));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let want = frame(&mut r, MAPPED, &mapped, None);
        let got = frame(&mut r, WALL, &triplanar, None);
        let off = far(&got, &want, 3);
        assert!(off < 200, "hw {hw}: {off} pixels differ");
        golden(&got, "layers2_triplanar");
    }
    // From above, a wall reads one line of the picture: x alone moves it.
    let above = SurfaceLayers::painted().with(0, picture.world(2.0));
    r.set_hw_tnl(true);
    let got = frame(&mut r, WALL, &above, None);
    let (low, high) = (pixel(&got, 0.3, 0.5), pixel(&got, 0.3, 3.5));
    assert!(
        (0..3).all(|k| low[k].abs_diff(high[k]) <= 2),
        "{low:?} {high:?}"
    );
}

#[test]
fn below_the_waterline_a_wall_darkens() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let set = SurfaceLayers::painted()
        .with(0, SurfaceLayer::new(PICTURE, 0.5, LayerBlend::Multiply))
        .wetting();
    r.upload_mesh(WALL, wall(world_uv, Color::WHITE));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let dry = frame(&mut r, WALL, &set, None);
        // Two heights of the water, one after the other and again: the
        // cached bind group follows.
        for (line, name) in [
            (1.0, "layers2_water_low"),
            (3.0, "layers2_water_high"),
            (1.0, "layers2_water_low"),
        ] {
            let wet = frame(&mut r, WALL, &set, Some(line));
            let (under, over) = (line - 0.4, line + 0.4);
            let luma = |p: [u8; 3]| p.iter().map(|&v| f32::from(v)).sum::<f32>();
            let ratio = luma(pixel(&wet, 0.7, under)) / luma(pixel(&dry, 0.7, under));
            assert!((0.5..0.8).contains(&ratio), "hw {hw} line {line}: {ratio}");
            let (a, b) = (pixel(&wet, 0.7, over), pixel(&dry, 0.7, over));
            assert!(
                (0..3).all(|k| a[k].abs_diff(b[k]) <= 2),
                "above {line}: {a:?} {b:?}"
            );
            golden(&wet, name);
        }
    }
}

/// A wall leaning so that it faces all three axes: its middle, its direction
/// and its corners.
const TILTED: ModelId = ModelId(73);
const CENTER: Vec3 = Vec3::new(0.0, 2.0, 0.0);

fn leaning() -> Vec3 {
    Vec3::new(0.48, 0.55, -0.68).normalized()
}

fn tilted() -> Vec<u8> {
    let n = leaning();
    let right = Vec3::new(0.0, 1.0, 0.0).cross(n).normalized();
    let up = n.cross(right);
    let v: Vec<DynVertex> = [(-2.5, -2.0), (2.5, -2.0), (-2.5, 2.0), (2.5, 2.0)]
        .iter()
        .map(|&(x, y)| DynVertex::new(CENTER + right * x + up * y, n, Color::WHITE))
        .collect();
    let mesh = DynamicMesh::new(&v, &[0, 2, 1, 1, 2, 3]).textured(WHITE);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut blob), Ok(blob.len()));
    blob
}

fn eye() -> Vec3 {
    Vec3::new(0.0, 2.0, -6.0)
}

/// Where the ray through pixel (`x`, `y`) meets the plane through [`CENTER`]
/// facing `n`.
fn on_plane(x: u32, y: u32, n: Vec3) -> Vec3 {
    // (The camera's own sine and cosine: the waterline is a millimetre fine.)
    let half = 55f32.to_radians() * 0.5;
    let focal = math3d::cos(half) / math3d::sin(half) * H as f32 * 0.5;
    let d = Vec3::new(
        (x as f32 + 0.5 - W as f32 * 0.5) / focal,
        -(y as f32 + 0.5 - H as f32 * 0.5) / focal,
        1.0,
    );
    eye() + d * ((CENTER - eye()).dot(n) / d.dot(n))
}

/// The light of `surface_ref` for a pixel of these walls, in bytes.
struct Lit {
    scene: RefScene,
    panel: Panel,
}

impl Lit {
    fn new(light: Light, linear: Option<LinearLight>) -> Lit {
        Lit {
            scene: RefScene {
                camera: Camera3 {
                    eye: eye(),
                    target: CENTER,
                    fov_y: 55f32.to_radians(),
                    ..Camera3::DEFAULT
                },
                light,
                linear,
                lamps: Vec::new(),
                panels: Vec::new(),
                pictures: Default::default(),
            },
            panel: Panel {
                model: TILTED,
                p: [Vec3::ZERO; 4],
                uv: [Vec2::new(0.0, 0.0); 4],
                base: WHITE,
                surface: Surface::NONE,
                params: ModelParams::DEFAULT,
                march: [255; 4],
            },
        }
    }

    fn pixel(&self, world: Vec3, n: Vec3, color: [f32; 3], gloss: f32) -> [f32; 3] {
        let shaded = set::Shaded {
            gloss,
            metal: 0.0,
            occlusion: 1.0,
        };
        let texel = Vec3::new(color[0], color[1], color[2]);
        let hit = Hit {
            panel: 0,
            world,
            uv: Vec2::new(0.0, 0.0),
            left: 1.0,
        };
        let out = match &self.scene.linear {
            Some(l) => {
                let albedo = decoded(texel);
                self.scene
                    .linear_pixel(l, &self.panel, &hit, n, albedo, &shaded, 1.0)
            }
            None => self
                .scene
                .base_pixel(&self.panel, &hit, n, n, texel, &shaded, false, 1.0),
        };
        out.map(|v| v * 255.0)
    }
}

/// The base tier under `light`, then the linear tier.
fn tiers(light: Light) -> [(&'static str, Lit, Option<LinearLight>); 2] {
    let linear = LinearLight {
        sun: Vec3::new(0.7, 0.7, 0.6),
        ambient: Ambient::Flat(Vec3::new(0.3, 0.3, 0.35)),
        ..LinearLight::DEFAULT
    };
    [
        ("base", Lit::new(light, None), None),
        ("linear", Lit::new(light, Some(linear)), Some(linear)),
    ]
}

/// One frame of `model` under `light` and the tier's lighting.
fn lit_frame(
    r: &mut PcRenderer,
    model: ModelId,
    set: &SurfaceLayers,
    line: Option<f32>,
    light: Light,
    linear: Option<&LinearLight>,
) -> Vec<u8> {
    r.begin_frame(CLEAR);
    r.set_camera(&Camera3 {
        eye: eye(),
        target: CENTER,
        fov_y: 55f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&light);
    r.set_linear_light(linear);
    r.set_waterline(line);
    let layers = r.surface_layers(set);
    let params = ModelParams {
        filter: TexFilter::Bilinear,
        double_sided: true,
        layers,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(model, &Mat34::IDENTITY, Material::VertexLit, &params);
    r.end_frame();
    r.read_offscreen()
}

fn off(px: &[u8], x: u32, y: u32, want: [f32; 3]) -> f32 {
    let i = ((y * W + x) * 4) as usize;
    (0..3)
        .map(|k| (f32::from(px[i + k]) - want[k].round()).abs())
        .fold(0.0, f32::max)
}

/// On a leaning wall, a slot seen from three sides blends the planes by the
/// normal, and one seen from above reads the world's x and z: the value of
/// each pixel, on both T&L paths and tiers.
#[test]
fn a_projected_slot_reads_the_worlds_planes_by_the_normal() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    r.upload_mesh(TILTED, tilted());
    let layer = SurfaceLayer::new(PICTURE, 1.0, LayerBlend::Multiply);
    let picture = Picture {
        side: SIDE,
        rgba: picture(),
    };
    let n = leaning();
    let white = Texel::new(1.0, 1.0, 1.0, 1.0);
    for (projection, slot, shot) in [
        (
            "triplanar",
            layer.triplanar(2.0),
            "layers2_triplanar_tilted",
        ),
        ("world", layer.world(2.0), "layers2_world_tilted"),
    ] {
        let set = SurfaceLayers::painted().with(0, slot);
        let color = |world: Vec3| {
            let mut t = [0.0; 3];
            let mut planes = 0;
            for (uv, w) in slot.samples(Vec2::new(0.0, 0.0), world, n) {
                planes += usize::from(w > 0.08);
                let got = picture.at(uv);
                t = core::array::from_fn(|k| t[k] + got[k] * w);
            }
            // (All three planes weigh on this wall.)
            assert_eq!(planes, if projection == "world" { 1 } else { 3 });
            let t = Texel::new(t[0], t[1], t[2], 1.0);
            let none = [0.0; 4];
            layers::shade4(
                &set,
                white,
                white,
                white,
                none.map(|_| 1.0),
                [t, white, white, white],
            )
            .rgb
        };
        for (name, lit, linear) in tiers(EVEN) {
            for hw in [true, false] {
                r.set_hw_tnl(hw);
                let got = lit_frame(&mut r, TILTED, &set, None, EVEN, linear.as_ref());
                let mut worst = 0.0f32;
                for y in (60..126).step_by(3) {
                    for x in (100..180).step_by(3) {
                        let world = on_plane(x, y, n);
                        let want = lit.pixel(world, n, color(world), 0.0);
                        worst = worst.max(off(&got, x, y, want));
                    }
                }
                assert!(worst <= 2.0, "{projection}, {name}, hw {hw}: {worst} off");
                if linear.is_none() && hw {
                    golden(&got, shot);
                }
            }
        }
    }
}

#[test]
fn below_the_waterline_a_surface_is_darker_and_shines() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    // One green layer over the white base: the color is a constant.
    let slot = SurfaceLayer::new(GREEN, 1.0, LayerBlend::Multiply);
    let set = SurfaceLayers::painted().with(0, slot).wetting();
    // A sun whose mirror image falls on the wall's foot.
    let sun = Light {
        dir: Vec3::new(0.0, -0.3, 1.0).normalized(),
        ambient: 0.4,
        ..DEFAULT_LIGHT
    };
    let n = Vec3::new(0.0, 0.0, -1.0);
    let color = Texel::from_bytes(GREEN_RGBA).rgb;
    let line = 1.0;
    let mut shone = 0.0f32;
    for (name, lit, linear) in tiers(sun) {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let got = lit_frame(&mut r, WALL, &set, Some(line), sun, linear.as_ref());
            let mut worst = 0.0f32;
            // A column through the water's edge.
            for y in 60..146 {
                let world = on_plane(W / 2, y, n);
                let wet = layers::wetness(world.y, line);
                let albedo = layers::wet_color(color, wet);
                let gloss = layers::wet_gloss(0.0, wet);
                let want = lit.pixel(world, n, albedo, gloss);
                worst = worst.max(off(&got, W / 2, y, want));
                let matte = lit.pixel(world, n, albedo, 0.0);
                shone = shone.max(want[1] - matte[1]);
            }
            assert!(worst <= 2.0, "{name}, hw {hw}: {worst} off");
        }
    }
    assert!(shone > 5.0, "no highlight to speak of: {shone}");
}

#[test]
fn the_controls_alpha_weighs_the_fourth_slot() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let mask = SpriteId(84);
    let control = [0, 0, 0, 100];
    r.upload_sprite_mipmapped(mask, SIDE, SIDE, &control.repeat((SIDE * SIDE) as usize));
    let fourth = SurfaceLayer::new(GREEN, 1.0, LayerBlend::Multiply);
    let set = SurfaceLayers::new(mask, 1.0).with(3, fourth);
    let white = Texel::new(1.0, 1.0, 1.0, 1.0);
    let green = Texel::from_bytes(GREEN_RGBA);
    let control = Texel::from_bytes(control);
    let want = layers::shade4(
        &set,
        white,
        white,
        control,
        [1.0; 4],
        [white, white, white, green],
    );
    let n = Vec3::new(0.0, 0.0, -1.0);
    for (name, lit, linear) in tiers(EVEN) {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let got = lit_frame(&mut r, WALL, &set, None, EVEN, linear.as_ref());
            let (x, y) = (W / 2, H / 2);
            let want = lit.pixel(on_plane(x, y, n), n, want.rgb, 0.0);
            let worst = off(&got, x, y, want);
            assert!(worst <= 2.0, "{name}, hw {hw}: {worst} off");
        }
    }
}

#[test]
fn vertex_colors_weigh_the_slots() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let solid = |r: &mut PcRenderer, id: SpriteId, c: [u8; 4]| {
        r.upload_sprite_mipmapped(id, SIDE, SIDE, &c.repeat((SIDE * SIDE) as usize));
    };
    let (red, blue) = (SpriteId(85), SpriteId(86));
    let (red_rgba, blue_rgba) = ([200, 50, 40, 255], [60, 80, 210, 255]);
    solid(&mut r, red, red_rgba);
    solid(&mut r, blue, blue_rgba);
    let slot = |id| SurfaceLayer::new(id, 1.0, LayerBlend::Multiply);
    let set = SurfaceLayers::painted()
        .with(0, slot(red))
        .with(1, slot(GREEN))
        .with(2, slot(blue));
    // Bottom left, bottom right, top left, top right: each slot's own corner.
    let corners: [[f32; 3]; 4] = [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 0.0],
    ];
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v: Vec<DynVertex> = [(-4.0, 0.0), (4.0, 0.0), (-4.0, 4.0), (4.0, 4.0)]
        .iter()
        .zip(corners)
        .map(|(&(x, y), c)| {
            let [cr, cg, cb] = c.map(|v| (v * 255.0) as u8);
            DynVertex::new(Vec3::new(x, y, 0.0), n, Color::rgb(cr, cg, cb))
        })
        .collect();
    let mesh = DynamicMesh::new(&v, &[0, 2, 1, 1, 2, 3]).textured(WHITE);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut blob), Ok(blob.len()));
    r.upload_mesh(WALL, blob);
    // The vertex color where the ray meets the wall (two triangles, split
    // from bottom right to top left).
    let painted = |x: f32, y: f32| -> [f32; 3] {
        let (u, v) = ((x + 4.0) / 8.0, y / 4.0);
        let w = if u + v <= 1.0 {
            [1.0 - u - v, u, v, 0.0]
        } else {
            [0.0, 1.0 - v, 1.0 - u, u + v - 1.0]
        };
        core::array::from_fn(|k| (0..4).map(|i| w[i] * corners[i][k]).sum())
    };
    let white = Texel::new(1.0, 1.0, 1.0, 1.0);
    let texels = [red_rgba, GREEN_RGBA, blue_rgba].map(Texel::from_bytes);
    for (name, lit, linear) in tiers(EVEN) {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let got = lit_frame(&mut r, WALL, &set, None, EVEN, linear.as_ref());
            let mut worst = 0.0f32;
            for y in (60..140).step_by(5) {
                for x in (50..270).step_by(7) {
                    let world = on_plane(x, y, n);
                    let [cr, cg, cb] = painted(world.x, world.y);
                    let want = layers::shade4(
                        &set,
                        white,
                        white,
                        white,
                        [cr, cg, cb, 1.0],
                        [texels[0], texels[1], texels[2], white],
                    );
                    let want = lit.pixel(world, n, want.rgb, 0.0);
                    worst = worst.max(off(&got, x, y, want));
                }
            }
            assert!(worst <= 2.0, "{name}, hw {hw}: {worst} off");
            if linear.is_none() && hw {
                golden(&got, "layers2_weights");
            }
        }
    }
}
