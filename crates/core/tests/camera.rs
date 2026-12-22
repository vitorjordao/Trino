//! `Camera3`'s roll (`up`), near plane and `world_to_screen`, through the
//! public API: what the view matrix does with a tilted up vector, how the
//! near plane moves the clip and the z-buffer value, that `world_to_screen`
//! is the T&L's projection bit for bit, and the rules the hardware paths
//! (the N64's RSP overlay, the GPU T&L's depth row) apply to a custom near.

mod common;

use common::*;
use trino_core::Caps;
use trino_core::render3d::{
    self, Camera3, DEFAULT_LIGHT, Mesh, NEAR_PLANE, RspReject, ScreenTri, TnlContext, tessellate,
};
use trino_core::{Listener, Mat34, ModelParams, Vec2, Vec3};

const DEG: f32 = core::f32::consts::PI / 180.0;

/// Looking down +Z from the origin, 60 degrees: the default camera moved.
fn ahead() -> Camera3 {
    Camera3 {
        eye: Vec3::ZERO,
        target: Vec3::new(0.0, 0.0, 1.0),
        ..Camera3::DEFAULT
    }
}

/// A triangle (both faces drawn) through `camera` on the 320x240 screen.
fn shoot(camera: &Camera3, corners: [Vec3; 3]) -> Vec<ScreenTri> {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let blob = tmdl(&corners, &[n, n, n], &[[255, 255, 255, 255]; 3], &[0, 1, 2]);
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let params = ModelParams {
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let mut out = Vec::new();
    tessellate(
        &mesh,
        &Mat34::IDENTITY,
        camera,
        &DEFAULT_LIGHT,
        &params,
        SCREEN,
        &mut |t| out.push(t),
    );
    out
}

#[test]
fn the_default_camera_is_what_it_was() {
    let c = Camera3::default();
    assert_eq!(c, Camera3::DEFAULT);
    assert_eq!(c.up, Vec3::new(0.0, 1.0, 0.0));
    assert_eq!(c.near, NEAR_PLANE);
    assert_eq!(c.near_plane(), NEAR_PLANE);
    // The very matrix `look_at` made before the up vector existed.
    assert_eq!(
        c.view(),
        Mat34::look_at(c.eye, c.target, Vec3::new(0.0, 1.0, 0.0))
    );
    let ctx = TnlContext::new(&c, &DEFAULT_LIGHT, SCREEN);
    assert_eq!(ctx.near(), 0.05);
    // A zero up is +Y too (a camera built field by field).
    let zero = Camera3 {
        up: Vec3::ZERO,
        ..c
    };
    assert_eq!(zero.view(), c.view());
}

#[test]
fn a_two_degree_roll_tilts_the_horizon_two_degrees() {
    let level = ahead();
    let banked = level.rolled(2.0 * DEG);
    // Two points on the horizon, left and right of the view axis.
    let (l, r) = (Vec3::new(-4.0, 0.0, 8.0), Vec3::new(4.0, 0.0, 8.0));
    let flat = (
        level.world_to_screen(l, SCREEN).unwrap(),
        level.world_to_screen(r, SCREEN).unwrap(),
    );
    assert_eq!(flat.0.y, flat.1.y, "no roll: the horizon is level");
    let tilt = (
        banked.world_to_screen(l, SCREEN).unwrap(),
        banked.world_to_screen(r, SCREEN).unwrap(),
    );
    // A positive roll banks the camera clockwise: the right end of the
    // horizon rises (a smaller y), the left end sinks.
    assert!(tilt.1.y < tilt.0.y, "{tilt:?}");
    let angle = (tilt.0.y - tilt.1.y).atan2(tilt.1.x - tilt.0.x);
    assert!((angle - 2.0 * DEG).abs() < 1e-3, "{angle}");
    // A negative roll is the mirror image.
    let other = level.rolled(-2.0 * DEG);
    let back = (
        other.world_to_screen(l, SCREEN).unwrap(),
        other.world_to_screen(r, SCREEN).unwrap(),
    );
    assert!(back.1.y > back.0.y, "{back:?}");
    // Rolling is about the view axis: the target stays at the center.
    let c = banked.world_to_screen(banked.target, SCREEN).unwrap();
    assert!(
        (c.x - 160.0).abs() < 1e-3 && (c.y - 120.0).abs() < 1e-3,
        "{c:?}"
    );
    // The up vector is what the view matrix honors (a hand-built one too).
    let by_hand = Camera3 {
        up: banked.up,
        ..level
    };
    assert_eq!(by_hand.view(), banked.view());
}

#[test]
fn roll_stacks_on_the_up_vector_it_has() {
    let a = ahead().rolled(1.0 * DEG).rolled(1.0 * DEG);
    let b = ahead().rolled(2.0 * DEG);
    let p = Vec3::new(3.0, 1.0, 9.0);
    let (pa, pb) = (
        a.world_to_screen(p, SCREEN).unwrap(),
        b.world_to_screen(p, SCREEN).unwrap(),
    );
    assert!(
        (pa.x - pb.x).abs() < 1e-2 && (pa.y - pb.y).abs() < 1e-2,
        "{pa:?} {pb:?}"
    );
    // Looking along the up vector there is nothing to roll about.
    let down = Camera3 {
        eye: Vec3::ZERO,
        target: Vec3::new(0.0, -1.0, 0.0),
        ..Camera3::DEFAULT
    };
    assert_eq!(down.rolled(0.5), down);
}

#[test]
fn world_to_screen_covers_in_view_off_screen_and_behind() {
    let cam = ahead();
    // In view: the target is the center, a point right of it is right of it.
    let c = cam
        .world_to_screen(Vec3::new(0.0, 0.0, 5.0), SCREEN)
        .unwrap();
    assert_eq!((c.x, c.y), (160.0, 120.0));
    let r = cam
        .world_to_screen(Vec3::new(1.0, 0.0, 5.0), SCREEN)
        .unwrap();
    assert!(r.x > 160.0 && r.y == 120.0);
    let up = cam
        .world_to_screen(Vec3::new(0.0, 1.0, 5.0), SCREEN)
        .unwrap();
    assert!(up.y < 120.0, "screen Y points down");
    assert_eq!(
        cam.world_to_screen_visible(Vec3::new(1.0, 0.0, 5.0), SCREEN),
        Some(r)
    );
    // Off screen: still a point (an arrow at the edge needs it), but not
    // a visible one.
    let far_right = Vec3::new(50.0, 0.0, 5.0);
    let off = cam.world_to_screen(far_right, SCREEN).unwrap();
    assert!(off.x > SCREEN.x, "{off:?}");
    assert_eq!(cam.world_to_screen_visible(far_right, SCREEN), None);
    let above = cam
        .world_to_screen(Vec3::new(0.0, 50.0, 5.0), SCREEN)
        .unwrap();
    assert!(above.y < 0.0);
    assert_eq!(
        cam.world_to_screen_visible(Vec3::new(0.0, 50.0, 5.0), SCREEN),
        None
    );
    // The picture's last pixel row is inside, the line below it is not.
    let edge = cam
        .world_to_screen(Vec3::new(0.0, -5.0, 5.0), SCREEN)
        .unwrap();
    assert!(edge.y > 120.0);
    // Behind the camera: nothing (the projection would mirror it).
    assert_eq!(cam.world_to_screen(Vec3::new(0.0, 0.0, -3.0), SCREEN), None);
    assert_eq!(
        cam.world_to_screen(Vec3::new(1.0, 2.0, -0.001), SCREEN),
        None
    );
    // Nearer than the plane: nothing; a hair past it: a point.
    let near = cam.near_plane();
    assert_eq!(
        cam.world_to_screen(Vec3::new(0.0, 0.0, near * 0.99), SCREEN),
        None
    );
    assert!(
        cam.world_to_screen(Vec3::new(0.0, 0.0, near * 1.01), SCREEN)
            .is_some()
    );
    // The screen size is the caller's: a 640x480 picture doubles every
    // coordinate of the 320x240 one around its own center.
    let big = Vec2::new(640.0, 480.0);
    let p = cam.world_to_screen(Vec3::new(1.0, 1.0, 5.0), big).unwrap();
    let q = cam
        .world_to_screen(Vec3::new(1.0, 1.0, 5.0), SCREEN)
        .unwrap();
    assert!((p.x - 2.0 * q.x).abs() < 1e-3 && (p.y - 2.0 * q.y).abs() < 1e-3);
}

#[test]
fn world_to_screen_is_the_projection_the_tnl_gives_a_vertex() {
    // A triangle well inside the frustum, so nothing is clipped: its three
    // screen points are the vertices' projections, to the last bit, under
    // every camera the feature adds (and the default).
    let corners = [
        Vec3::new(-1.3, 0.4, 6.0),
        Vec3::new(1.1, -0.7, 6.5),
        Vec3::new(0.2, 1.6, 7.25),
    ];
    let cams = [
        Camera3::default(),
        Camera3 {
            eye: Vec3::new(0.3, 0.2, -2.0),
            target: Vec3::new(0.0, 0.5, 6.0),
            ..Camera3::DEFAULT
        },
        ahead(),
        ahead().rolled(2.0 * DEG),
        ahead().rolled(-17.5 * DEG),
        Camera3 {
            near: 0.3,
            ..ahead().rolled(2.0 * DEG)
        },
        Camera3 {
            eye: Vec3::new(2.0, 3.0, -1.0),
            target: Vec3::new(-0.5, 0.0, 6.5),
            fov_y: 40.0 * DEG,
            ..Camera3::DEFAULT
        }
        .rolled(0.6),
    ];
    for (i, cam) in cams.iter().enumerate() {
        let tris = shoot(cam, corners);
        assert_eq!(tris.len(), 1, "camera {i}");
        for (k, p) in corners.iter().enumerate() {
            let want = cam.world_to_screen(*p, SCREEN).unwrap();
            assert!(
                tris[0].pts.contains(&want),
                "camera {i}, vertex {k}: {want:?} not in {:?}",
                tris[0].pts
            );
        }
        // And through a context that is reused (the HUD path).
        let ctx = TnlContext::new(cam, &DEFAULT_LIGHT, SCREEN);
        for p in corners {
            assert_eq!(ctx.world_to_screen(p), cam.world_to_screen(p, SCREEN));
        }
    }
}

#[test]
fn a_stereo_eye_projects_through_its_shifted_center() {
    let ctx = TnlContext::new(&ahead(), &DEFAULT_LIGHT, SCREEN);
    let eye = ctx.with_eye(0.2, 4.0);
    // A point on the convergence plane keeps its mono pixel in both eyes.
    let p = Vec3::new(0.7, 0.3, 4.0);
    let (m, e) = (
        ctx.world_to_screen(p).unwrap(),
        eye.world_to_screen(p).unwrap(),
    );
    assert!(
        (m.x - e.x).abs() < 1e-3 && (m.y - e.y).abs() < 1e-3,
        "{m:?} {e:?}"
    );
    let far = Vec3::new(0.7, 0.3, 20.0);
    assert_ne!(ctx.world_to_screen(far), eye.world_to_screen(far));
}

#[test]
fn the_near_plane_moves_the_clip_and_the_depth() {
    // A triangle from 0.1 m to 6 m in front of the camera.
    let spanning = [
        Vec3::new(-0.02, -0.02, 0.1),
        Vec3::new(0.02, -0.02, 0.1),
        Vec3::new(0.0, 0.6, 6.0),
    ];
    let thin = |near: f32| {
        let cam = Camera3 { near, ..ahead() };
        let tris = shoot(&cam, spanning);
        let min_w = tris
            .iter()
            .flat_map(|t| t.w)
            .fold(f32::MAX, |a, w| a.min(w));
        (tris, min_w)
    };
    let (default, w_default) = thin(0.05);
    let (far_plane, w_far) = thin(0.3);
    assert!(!default.is_empty() && !far_plane.is_empty());
    assert!((0.05 * 0.999..0.3).contains(&w_default), "{w_default}");
    assert!(
        w_far >= 0.3 * 0.999,
        "{w_far}: nothing nearer than 0.3 survives"
    );
    // The z-buffer value is 1 - near / w, 0 at the plane, on every vertex.
    for (near, tris) in [(0.05f32, &default), (0.3, &far_plane)] {
        for t in tris.iter() {
            for k in 0..3 {
                let want = 1.0 - near / t.w[k];
                assert!(
                    (t.z[k] - want).abs() < 1e-5,
                    "near {near}: {} vs {want}",
                    t.z[k]
                );
            }
        }
    }
    // The same point is deeper in the buffer under the farther plane.
    let p = [
        Vec3::new(-0.5, -0.5, 3.0),
        Vec3::new(0.5, -0.5, 3.0),
        Vec3::new(0.0, 0.5, 3.0),
    ];
    let z = |near: f32| shoot(&Camera3 { near, ..ahead() }, p)[0].z[0];
    assert!(z(0.3) < z(0.05), "1 - near / w shrinks as near grows");
    // A triangle wholly nearer than the plane is gone.
    let close = [
        Vec3::new(-0.05, -0.05, 0.2),
        Vec3::new(0.05, -0.05, 0.2),
        Vec3::new(0.0, 0.05, 0.2),
    ];
    assert_eq!(
        shoot(
            &Camera3 {
                near: 0.1,
                ..ahead()
            },
            close
        )
        .len(),
        1
    );
    assert!(
        shoot(
            &Camera3 {
                near: 0.3,
                ..ahead()
            },
            close
        )
        .is_empty()
    );
}

#[test]
fn the_near_plane_is_kept_inside_what_the_depth_buffers_hold() {
    let near = |v: f32| Camera3 { near: v, ..ahead() }.near_plane();
    assert_eq!(near(0.3), 0.3);
    assert_eq!(near(Camera3::NEAR_MIN), Camera3::NEAR_MIN);
    assert_eq!(near(Camera3::NEAR_MAX), Camera3::NEAR_MAX);
    // Out of range: clamped, never a plane the buffers cannot order.
    assert_eq!(near(0.001), Camera3::NEAR_MIN);
    assert_eq!(near(40.0), Camera3::NEAR_MAX);
    // Garbage is the default plane.
    for bad in [0.0, -1.0, f32::NAN, f32::NEG_INFINITY] {
        assert_eq!(near(bad), NEAR_PLANE, "{bad}");
    }
    assert_eq!(near(f32::INFINITY), Camera3::NEAR_MAX);
    // The context and the projection use the clamped value.
    let c = Camera3 {
        near: 0.001,
        ..ahead()
    };
    assert_eq!(
        TnlContext::new(&c, &DEFAULT_LIGHT, SCREEN).near(),
        Camera3::NEAR_MIN
    );
    assert_eq!(
        c.world_to_screen(Vec3::new(0.0, 0.0, 0.02), SCREEN),
        None,
        "0.02 is nearer than the plane in use (0.025)"
    );
}

#[test]
fn the_n64_depth_buffer_resolves_more_under_a_farther_near_plane() {
    let n64 = Caps::N64;
    // Past a few meters the RDP's 18-bit z has fixed steps of 2^-18, so the
    // smallest depth difference it separates is w^2 / (near * 2^18).
    let at = |near: f32, w: f32| n64.depth_resolution(near, w);
    let (d, far) = (at(0.05, 100.0), at(0.3, 100.0));
    assert!(
        (d - 100.0 * 100.0 / (0.05 * 262_144.0)).abs() < 0.01 * d,
        "{d}"
    );
    assert!(
        far < d / 5.0,
        "0.3 resolves {far} m at 100 m, 0.05 resolves {d} m"
    );
    // The smallest near the camera keeps still separates a meter or two
    // at 100 m; below it the far limit stops being ordered.
    assert!(at(Camera3::NEAR_MIN, 100.0) < 1.6);
    assert!(at(0.01, 100.0) > 3.0);
    const { assert!(Camera3::NEAR_MIN * 262_144.0 > render3d::RSP_MAX_DEPTH) };
    // Close up, the compressed format's mantissa dominates: the resolution
    // is a fixed fraction of the depth, whatever the near plane.
    let (a, b) = (at(0.05, 2.0), at(0.3, 2.0));
    assert!((a - b).abs() < 1e-3 * a.max(b), "{a} {b}");
    // The PC's 22-bit buffer, in the same unit.
    assert!(Caps::PC.depth_resolution(0.05, 100.0) < d / 10.0);
}

#[test]
fn the_rsp_keeps_to_its_baked_near_plane() {
    let blob = bounded_cube();
    let cube = Mesh::from_tmdl(&blob).unwrap();
    let model =
        Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(0.0, 0.0, 4.0));
    let o = ModelParams::DEFAULT;
    let ctx = |cam: &Camera3| TnlContext::new(cam, &DEFAULT_LIGHT, SCREEN);
    let plain = ahead();
    assert!(render3d::rsp_check(&ctx(&plain), &cube, &model, &o).is_ok());
    // Rolled: the overlay only needs the view matrix, so it still takes it.
    let banked = plain.rolled(2.0 * DEG);
    assert!(render3d::rsp_check(&ctx(&banked), &cube, &model, &o).is_ok());
    // Another near plane: the CPU T&L draws it.
    for near in [0.3, 0.1, 0.03] {
        let custom = Camera3 { near, ..plain };
        assert_eq!(
            render3d::rsp_check(&ctx(&custom), &cube, &model, &o).map(|_| ()),
            Err(RspReject::CustomNear),
            "{near}"
        );
    }
    // A near the camera clamps to the default is the default.
    let junk = Camera3 {
        near: f32::NAN,
        ..plain
    };
    assert!(render3d::rsp_check(&ctx(&junk), &cube, &model, &o).is_ok());
    assert_eq!(RspReject::CustomNear.label(), "custom near plane");
    // The sphere band test says the same (the pan memo asks it directly).
    let c = ctx(&Camera3 { near: 0.3, ..plain });
    assert!(!render3d::rsp_band(&c, Vec3::new(0.0, 0.0, 4.0), 1.0));
}

#[test]
fn the_gpu_depth_row_follows_the_near_plane() {
    // The hardware paths divide this matrix's rows by the view depth: the
    // depth row must give the CPU path's `1 - near / w`.
    let model =
        Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(0.2, -0.1, 3.0));
    for near in [0.05, 0.3, 0.8] {
        for cam in [
            Camera3 { near, ..ahead() },
            Camera3 { near, ..ahead() }.rolled(2.0 * DEG),
        ] {
            let ctx = TnlContext::new(&cam, &DEFAULT_LIGHT, SCREEN);
            let mv = ctx.projection().0.mul(&model);
            let m = render3d::gpu_screen_matrix(&ctx, &mv);
            for p in [Vec3::new(0.3, 0.2, 0.1), Vec3::new(-1.0, 0.5, 2.0)] {
                let row = |r: usize| m[r][0] * p.x + m[r][1] * p.y + m[r][2] * p.z + m[r][3];
                let w = row(3);
                let z = row(2) / w;
                assert!((z - (1.0 - near / w)).abs() < 1e-5, "near {near}: {z}");
                // And x, y are the pixel the context projects to.
                let world = model.transform_point(p);
                let px = ctx.world_to_screen(world).unwrap();
                assert!((row(0) / w - px.x).abs() < 1e-2 && (row(1) / w - px.y).abs() < 1e-2);
            }
        }
    }
}

#[test]
fn the_pc_gpu_path_sorts_by_the_planes_depth() {
    let blob = bounded_cube();
    let cube = Mesh::from_tmdl(&blob).unwrap();
    // A copy whose center is behind the near plane sorts at the plane.
    let mv =
        Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(0.0, 0.0, 0.1));
    assert_eq!(render3d::pc_sort_depth(&cube, &mv, 0.05), 0.1);
    assert_eq!(render3d::pc_sort_depth(&cube, &mv, 0.3), 0.3);
}

#[test]
fn a_stereo_eye_keeps_the_roll_and_the_near_plane() {
    let cam = Camera3 {
        near: 0.3,
        ..ahead().rolled(2.0 * DEG)
    };
    let eye = trino_core::stereo::eye_camera(&cam, 0.1);
    assert_eq!((eye.up, eye.near, eye.fov_y), (cam.up, cam.near, cam.fov_y));
    // The eye moved along the rolled camera's right (its right wing is
    // down after a clockwise roll), not along world X.
    assert!(eye.eye.y < cam.eye.y, "{:?}", eye.eye);
}

#[test]
fn the_listener_hears_to_the_rolled_cameras_right() {
    let flat = Listener::from_camera(&ahead());
    assert!((flat.right.x - 1.0).abs() < 1e-4 && flat.right.y == 0.0 && flat.right.z == 0.0);
    let banked = Listener::from_camera(&ahead().rolled(10.0 * DEG));
    // A clockwise roll lowers the right wing: the ear follows it.
    assert!(
        banked.right.y < -0.17 && banked.right.x < 1.0,
        "{:?}",
        banked.right
    );
}

#[test]
fn a_hud_marker_follows_the_world_point_through_a_rolled_camera() {
    // snippet: camera-roll-marker
    // A camera banked 2 degrees along a curved track, its near plane at 0.3.
    let camera = Camera3 {
        eye: Vec3::new(0.0, 1.5, -6.0),
        target: Vec3::new(0.0, 1.0, 0.0),
        near: 0.3,
        ..Camera3::DEFAULT
    }
    .rolled(2.0 * core::f32::consts::PI / 180.0);
    // A marker over an enemy's head, on a picture `screen` pixels big: `None`
    // when the point is behind the camera or off the picture, so the marker
    // is simply not drawn there.
    let screen = Vec2::new(320.0, 240.0);
    let head = Vec3::new(1.0, 2.2, 3.0);
    let marker = camera.world_to_screen_visible(head, screen);
    // snippet: end
    let at = marker.expect("the head is on the picture");
    assert!(at.x > 160.0 && at.y < 120.0, "{at:?}");
    assert_eq!(
        camera.world_to_screen_visible(Vec3::new(0.0, 2.0, -9.0), screen),
        None
    );
}
