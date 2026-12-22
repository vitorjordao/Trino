//! `Camera3`'s roll, near plane and `world_to_screen` in pixels, on every
//! PC rendering path (the GPU T&L, the core's CPU T&L) and both console
//! profiles: the picture shows a 2 degree roll, `world_to_screen` lands on
//! the pixel the T&L drew, and a farther near plane clips what is nearer
//! while keeping the z-buffer's order.

mod common;

use common::headless;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, TMDL_MAGIC};
use trino_core::{
    Color, Material, ModelId, ModelParams, Renderer, Shading, Transform3, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const DEG: f32 = core::f32::consts::PI / 180.0;
const QUAD: ModelId = ModelId(0x0CA3_0001);

/// A unit quad in the XY plane (corners at +-0.5), unlit and white.
fn quad_tmdl() -> Vec<u8> {
    let pos = [
        [-0.5f32, -0.5, 0.0],
        [0.5, -0.5, 0.0],
        [0.5, 0.5, 0.0],
        [-0.5, 0.5, 0.0],
    ];
    let idx = [0u16, 1, 2, 0, 2, 3];
    let mut b = Vec::new();
    b.extend_from_slice(TMDL_MAGIC);
    b.extend_from_slice(&4u32.to_le_bytes());
    b.extend_from_slice(&6u32.to_le_bytes());
    for p in pos {
        for v in p {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    for _ in 0..4 {
        for v in [0.0f32, 0.0, -1.0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    for _ in 0..4 {
        b.extend_from_slice(&[255, 255, 255, 255]);
    }
    for i in idx {
        b.extend_from_slice(&i.to_le_bytes());
    }
    b
}

fn params(tint: Color) -> ModelParams {
    ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        tint,
        ..ModelParams::DEFAULT
    }
}

fn ahead() -> Camera3 {
    Camera3 {
        eye: Vec3::ZERO,
        target: Vec3::new(0.0, 0.0, 1.0),
        ..Camera3::DEFAULT
    }
}

/// One frame of `cards` (position, scale, tint) through `cam`.
fn frame(r: &mut PcRenderer, cam: &Camera3, cards: &[(Vec3, Vec3, Color)]) {
    r.begin_frame(Color::BLACK);
    r.set_camera(cam);
    r.set_light(&DEFAULT_LIGHT);
    for &(position, scale, tint) in cards {
        r.draw_model(
            QUAD,
            &Transform3 {
                position,
                scale,
                ..Transform3::default()
            },
            Material::VertexLit,
            &params(tint),
        );
    }
    r.end_frame();
}

fn lit(c: Color) -> bool {
    c.r > 200 && c.g > 200 && c.b > 200
}

fn dark(c: Color) -> bool {
    c.r < 40 && c.g < 40 && c.b < 40
}

fn px(r: &mut PcRenderer, p: Vec2, dx: f32, dy: f32) -> Color {
    r.read_pixel((p.x + dx).floor() as u32, (p.y + dy).floor() as u32)
        .unwrap()
}

/// The four ways this machine can draw: the profile and whether the GPU
/// T&L is on.
const PATHS: [(&str, SimProfile, bool); 4] = [
    ("native GPU T&L", SimProfile::Native, true),
    ("native CPU T&L", SimProfile::Native, false),
    ("N64 profile", SimProfile::N64, false),
    ("3DS profile", SimProfile::N3ds, false),
];

fn setup(profile: SimProfile, gpu: bool) -> Option<PcRenderer> {
    let mut r = headless(profile)?;
    r.set_hw_tnl(gpu);
    r.upload_mesh(QUAD, quad_tmdl());
    Some(r)
}

#[test]
fn a_two_degree_roll_tilts_the_picture_on_every_path() {
    for (label, profile, gpu) in PATHS {
        let Some(mut r) = setup(profile, gpu) else {
            return;
        };
        let (w, h) = r.internal_size();
        let screen = Vec2::new(w as f32, h as f32);
        // A thin bar across the view, 5 m wide and 0.08 m tall, 4 m ahead.
        let bar = [(
            Vec3::new(0.0, 0.0, 4.0),
            Vec3::new(5.0, 0.08, 1.0),
            Color::WHITE,
        )];
        let ends = [Vec3::new(-2.2, 0.0, 4.0), Vec3::new(2.2, 0.0, 4.0)];
        let level = ahead();
        let banked = ahead().rolled(2.0 * DEG);

        // Level: both ends sit on the same row, which is the bar.
        frame(&mut r, &level, &bar);
        let l: Vec<Vec2> = ends
            .iter()
            .map(|e| level.world_to_screen(*e, screen).unwrap())
            .collect();
        assert_eq!(l[0].y, l[1].y, "{label}");
        for p in &l {
            assert!(
                lit(px(&mut r, *p, 0.0, 0.0)),
                "{label}: level bar end {p:?}"
            );
        }

        // Banked: the ends move to different rows, and the bar follows
        // them. The row each end had when level is now off the bar at the
        // end that moved away from it.
        frame(&mut r, &banked, &bar);
        let b: Vec<Vec2> = ends
            .iter()
            .map(|e| banked.world_to_screen(*e, screen).unwrap())
            .collect();
        let rise = b[0].y - b[1].y;
        assert!(
            rise > screen.y * 0.02,
            "{label}: the roll is visible ({rise} px)"
        );
        for p in &b {
            assert!(
                lit(px(&mut r, *p, 0.0, 0.0)),
                "{label}: banked bar end {p:?}"
            );
        }
        // The right end rose: where the level bar was, it is dark now.
        assert!(
            dark(px(&mut r, l[1], 0.0, 0.0)),
            "{label}: the right end left its level row"
        );
        assert!(
            dark(px(&mut r, l[0], 0.0, 0.0)),
            "{label}: the left end left its level row"
        );
        // The center did not move.
        let c = banked
            .world_to_screen(Vec3::new(0.0, 0.0, 4.0), screen)
            .unwrap();
        assert!(lit(px(&mut r, c, 0.0, 0.0)), "{label}: center");
    }
}

#[test]
fn world_to_screen_lands_on_the_pixel_the_tnl_drew() {
    for (label, profile, gpu) in PATHS {
        let Some(mut r) = setup(profile, gpu) else {
            return;
        };
        let (w, h) = r.internal_size();
        let screen = Vec2::new(w as f32, h as f32);
        let center = Vec3::new(0.7, -0.4, 4.0);
        let (half, hh) = (0.6f32, 0.45f32);
        let card = [(center, Vec3::new(2.0 * half, 2.0 * hh, 1.0), Color::WHITE)];
        for (name, cam) in [
            ("level", ahead()),
            ("banked", ahead().rolled(2.0 * DEG)),
            (
                "banked, near 0.3, moved",
                Camera3 {
                    eye: Vec3::new(0.4, 0.6, -0.5),
                    near: 0.3,
                    ..ahead().rolled(2.0 * DEG)
                },
            ),
        ] {
            frame(&mut r, &cam, &card);
            let mid = cam.world_to_screen(center, screen).unwrap();
            assert!(
                lit(px(&mut r, mid, 0.0, 0.0)),
                "{label}/{name}: center {mid:?}"
            );
            // Each corner's projection is the card's corner on the picture:
            // three pixels inside it the card is drawn, outside it
            // is not. (The step is along the diagonal toward the center.)
            for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let corner = Vec3::new(center.x + sx * half, center.y + sy * hh, center.z);
                let at = cam.world_to_screen(corner, screen).unwrap();
                let toward = Vec2::new(mid.x - at.x, mid.y - at.y);
                let len = (toward.x * toward.x + toward.y * toward.y).sqrt();
                let (ux, uy) = (toward.x / len, toward.y / len);
                assert!(
                    lit(px(&mut r, at, ux * 3.0, uy * 3.0)),
                    "{label}/{name}: inside corner ({sx},{sy}) at {at:?}"
                );
                assert!(
                    dark(px(&mut r, at, -ux * 3.0, -uy * 3.0)),
                    "{label}/{name}: outside corner ({sx},{sy}) at {at:?}"
                );
            }
        }
    }
}

#[test]
fn a_farther_near_plane_clips_what_is_nearer_and_keeps_the_depth_order() {
    for (label, profile, gpu) in PATHS {
        let Some(mut r) = setup(profile, gpu) else {
            return;
        };
        let (w, h) = r.internal_size();
        let mid = Vec2::new(w as f32 * 0.5, h as f32 * 0.5);
        // A card 0.2 m ahead, filling much of the picture.
        let close = [(
            Vec3::new(0.0, 0.0, 0.2),
            Vec3::new(0.2, 0.2, 1.0),
            Color::WHITE,
        )];
        for (near, shown) in [(0.05f32, true), (0.1, true), (0.3, false)] {
            let cam = Camera3 { near, ..ahead() };
            frame(&mut r, &cam, &close);
            let c = px(&mut r, mid, 0.0, 0.0);
            assert_eq!(lit(c), shown, "{label}: near {near}: {c:?}");
            assert!(shown || dark(c), "{label}: near {near}: {c:?}");
        }
        // Two overlapping cards, the nearer drawn first: the z-buffer, built
        // from `1 - near / w`, still keeps it in front.
        let gray = Color::rgb(90, 90, 90);
        let pair = [
            (
                Vec3::new(0.0, 0.0, 1.0),
                Vec3::new(1.0, 1.0, 1.0),
                Color::WHITE,
            ),
            (Vec3::new(0.0, 0.0, 2.0), Vec3::new(3.0, 3.0, 1.0), gray),
        ];
        for near in [0.05f32, 0.3, 0.9] {
            let cam = Camera3 { near, ..ahead() };
            frame(&mut r, &cam, &pair);
            let c = px(&mut r, mid, 0.0, 0.0);
            assert!(
                lit(c),
                "{label}: near {near}: the nearer card is hidden: {c:?}"
            );
            // Outside the small card the far one shows.
            let side = px(&mut r, mid, h as f32 * 0.55, 0.0);
            assert!(
                side.r > 60 && side.r < 130,
                "{label}: near {near}: far card {side:?}"
            );
        }
    }
}
