//! Where two surfaces meet, no light leaks through the sun's map in cascades
//! (ADR 0135): a wall under a flat eave and one under a sloped roof. A leak
//! is a lit pixel whose ray to the sun is blocked, away from the shadow's
//! own soft edge. Three cascades leave none; one map over the same 60 m
//! leaks along the contact (its texel, and so its bias, is larger).

use trino_asset_pipeline::{Pivot, Primitive, Shape};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Color, Material, ModelId, ModelParams, Renderer, ShadowCast, ShadowSettings, Vec3, math3d,
    math3d::Mat34,
};
use trino_platform_pc::{PcRenderer, SimProfile};

/// A box by its center, size and turn about the z axis.
#[derive(Clone, Copy)]
struct Block {
    center: Vec3,
    size: Vec3,
    roll: f32,
}

const SUN: Vec3 = Vec3::new(0.25, -0.6, 0.75);
const SIZE: (u32, u32) = (1280, 720);
/// Pixels around a lit one that are the shadow's soft edge.
const EDGE: usize = 4;

fn block(c: [f32; 3], s: [f32; 3], roll: f32) -> Block {
    Block {
        center: Vec3::new(c[0], c[1], c[2]),
        size: Vec3::new(s[0], s[1], s[2]),
        roll,
    }
}

impl Block {
    fn matrix(&self) -> Mat34 {
        Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, 0.0, self.roll),
            Vec3::new(1.0, 1.0, 1.0),
            self.center,
        )
    }

    /// Where the ray `o + d t` enters, and the face's normal.
    fn hit(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
        // Into the box's own space: its axes are the matrix's columns.
        let m = self.matrix().m;
        let axis = |i: usize| Vec3::new(m[0][i], m[1][i], m[2][i]);
        let from = o - self.center;
        let half = [self.size.x * 0.5, self.size.y * 0.5, self.size.z * 0.5];
        let (mut near, mut far, mut normal) = (f32::MIN, f32::MAX, Vec3::ZERO);
        for (i, &half) in half.iter().enumerate() {
            let (p, v) = (from.dot(axis(i)), d.dot(axis(i)));
            if v.abs() < 1e-9 {
                if p.abs() > half {
                    return None;
                }
                continue;
            }
            let (a, b) = ((-half - p) / v, (half - p) / v);
            if a.min(b) > near {
                near = a.min(b);
                normal = axis(i) * -v.signum();
            }
            far = far.min(a.max(b));
        }
        (near <= far && far > 0.0).then_some((near, normal))
    }
}

fn frame(
    r: &mut PcRenderer,
    blocks: &[Block],
    camera: &Camera3,
    s: Option<&ShadowSettings>,
) -> Vec<u8> {
    r.begin_frame(Color::BLACK);
    r.set_camera(camera);
    r.set_light(&Light {
        dir: SUN,
        ambient: 0.45,
        fog: trino_core::Fog::NONE,
        ..Light::DEFAULT
    });
    r.set_shadows(s);
    for (i, b) in blocks.iter().enumerate() {
        let params = ModelParams {
            shadow: ShadowCast::Mesh,
            ..ModelParams::DEFAULT
        };
        let id = ModelId(0x6300 + i as u32);
        r.draw_model_matrix(id, &b.matrix(), Material::VertexLit, &params);
    }
    r.end_frame();
    r.read_offscreen()
}

#[derive(Clone, Copy, PartialEq)]
enum Truth {
    /// Background, or a face the sun's lighting darkens by itself.
    Other,
    Lit,
    /// In shade, and whether it is along the crease.
    Shade(bool),
}

/// For one and three cascades: the leaking pixels along the crease and
/// elsewhere.
fn leaks(
    r: &mut PcRenderer,
    blocks: &[Block],
    camera: &Camera3,
    crease: impl Fn(Vec3) -> bool,
    name: &str,
) -> [(u32, u32); 2] {
    for (i, b) in blocks.iter().enumerate() {
        let mesh = Primitive {
            shape: Shape::Box {
                size: [b.size.x, b.size.y, b.size.z],
            },
            color: [200, 190, 170, 255],
            pivot: Pivot::Center,
            ..Primitive::default()
        }
        .build()
        .encode()
        .unwrap();
        r.upload_mesh(ModelId(0x6300 + i as u32), mesh);
    }
    let (w, h) = (SIZE.0 as usize, SIZE.1 as usize);
    let view = camera.view().m;
    let half = camera.fov_y * 0.5;
    let focal = math3d::cos(half) / math3d::sin(half) * h as f32 * 0.5;
    let axis = |i: usize| Vec3::new(view[i][0], view[i][1], view[i][2]);
    let toward = (-SUN).normalized();
    let truth: Vec<Truth> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let d = axis(0) * ((x as f32 + 0.5 - w as f32 * 0.5) / focal)
                + axis(1) * (-(y as f32 + 0.5 - h as f32 * 0.5) / focal)
                + axis(2);
            let hit = blocks
                .iter()
                .filter_map(|b| b.hit(camera.eye, d))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((t, n)) = hit else {
                return Truth::Other;
            };
            let p = camera.eye + d * t;
            let from = p + n * 0.002;
            if n.dot(toward) <= 0.25 {
                Truth::Other
            } else if blocks.iter().any(|b| b.hit(from, toward).is_some()) {
                Truth::Shade(crease(p))
            } else {
                Truth::Lit
            }
        })
        .collect();
    let by_edge = |i: usize| {
        let (x, y) = (i % w, i / w);
        (y.saturating_sub(EDGE)..=(y + EDGE).min(h - 1)).any(|y| {
            (x.saturating_sub(EDGE)..=(x + EDGE).min(w - 1)).any(|x| truth[y * w + x] == Truth::Lit)
        })
    };
    let lit = frame(r, blocks, camera, None);
    [1u8, 3].map(|cascades| {
        let s = ShadowSettings {
            distance: 60.0,
            color: Color::rgba(0, 0, 0, 200),
            cascades,
            ..ShadowSettings::DEFAULT
        };
        let img = frame(r, blocks, camera, Some(&s));
        if let Ok(dir) = std::env::var("TRINO_SHADOW_SHOTS") {
            std::fs::create_dir_all(&dir).unwrap();
            let file = std::fs::File::create(format!("{dir}/{name}_{cascades}.png")).unwrap();
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), SIZE.0, SIZE.1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&img).unwrap();
        }
        let (mut near, mut far, mut border, mut seen) = (0, 0, 0, 0);
        for (i, t) in truth.iter().enumerate() {
            let Truth::Shade(at_crease) = *t else {
                continue;
            };
            let sum = |img: &[u8]| img[i * 4..i * 4 + 3].iter().map(|&c| c as f32).sum::<f32>();
            seen += 1;
            // Less than half of what the shadow takes away.
            if sum(&lit) - sum(&img) >= 0.5 * sum(&lit) * 200.0 / 255.0 || by_edge(i) {
                continue;
            }
            let (x, y) = (i % w, i / w);
            if x == 0 || y == 0 || x == w - 1 || y == h - 1 {
                border += 1;
            } else if at_crease {
                near += 1;
            } else {
                far += 1;
            }
        }
        eprintln!(
            "{name}, {cascades} map(s): {seen} shaded, leaks {near} along the crease, {far} \
             elsewhere, {border} on the picture's edge"
        );
        assert!(seen > 5000, "{seen}");
        (near, far + border)
    })
}

#[test]
fn creases_leak_no_light() {
    let Ok(mut r) = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) else {
        assert!(std::env::var("TRINO_REQUIRE_GPU").is_err());
        return;
    };
    r.set_internal_size(SIZE.0, SIZE.1);
    let camera = |eye: [f32; 3], target: [f32; 3]| Camera3 {
        eye: Vec3::new(eye[0], eye[1], eye[2]),
        target: Vec3::new(target[0], target[1], target[2]),
        fov_y: 0.9,
        ..Camera3::DEFAULT
    };
    let floor = block([0.0, -0.25, 3.0], [12.0, 0.5, 12.0], 0.0);
    // A wall under an eave that reaches 1 m past it.
    let eave = [
        floor,
        block([0.0, 1.5, 6.25], [6.0, 3.0, 0.5], 0.0),
        block([0.0, 3.05, 5.75], [6.4, 0.1, 1.5], 0.0),
    ];
    let flat = leaks(
        &mut r,
        &eave,
        &camera([2.5, 1.7, 0.5], [0.0, 2.3, 6.0]),
        |p| p.y > 2.9 && p.z > 5.9,
        "eave",
    );
    // A roof's slope against a gable: a thin slab at 35 degrees through the
    // wall's face.
    let (roll, middle) = (0.61, Vec3::new(0.0, 2.4, 5.75));
    let rake = [
        floor,
        block([0.0, 2.0, 6.25], [6.0, 4.0, 0.5], 0.0),
        block([middle.x, middle.y, middle.z], [6.0, 0.1, 1.5], roll),
    ];
    let up = {
        let m = rake[2].matrix().m;
        Vec3::new(m[0][1], m[1][1], m[2][1])
    };
    let sloped = leaks(
        &mut r,
        &rake,
        &camera([2.0, 1.4, 1.0], [0.0, 2.2, 6.0]),
        // Within 10 cm under the slab, on the wall's face.
        |p| p.z > 5.9 && (-0.15..0.0).contains(&(p - middle).dot(up)),
        "rake",
    );
    for [one, three] in [flat, sloped] {
        assert_eq!(three, (0, 0), "leaks with three maps, {one:?} with one");
        assert!(
            one.0 + one.1 > 0,
            "the probe no longer finds one map's leak"
        );
    }
}
