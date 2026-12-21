//! Physics 2.2 (issue #181, ADR 0035 §17–§21): a box turned about Y is exact
//! in rays, shape casts, overlaps and triggers, and an overlap has a depth
//! and a direction. Tolerances of tests against analytic numbers are 2e-3:
//! scenes' degrees go through `to_radians` and then the core's `sin`, whose
//! error is ~1e-4. Tests that compare two engine paths use `==`.

use trino_core::physics::{BoxTurn, Collider, Shape, Yaw, box_turn};
use trino_core::{Aabb, Mat34, Solid, Vec3};

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.next() * (hi - lo)
    }
}

fn yaw_matrix(rot_y: f32, scale: Vec3, pos: Vec3) -> Mat34 {
    Mat34::from_rotation_scale_translation(v(0.0, rot_y, 0.0), scale, pos)
}

fn close(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

fn yawed(turn: BoxTurn) -> Yaw {
    match turn {
        BoxTurn::Yawed(y) => y,
        other => panic!("expected a yawed box, got {other:?}"),
    }
}

/// The same box up to the one ambiguity of a turn of exactly 45°, which may
/// fold either way by one ulp of the core's `sin` (the axis' `az` flips sign
/// and the halves swap).
fn same_box(a: &Yaw, b: &Yaw, tol: f32) -> bool {
    let ((ax, az), (hx, hz)) = (a.axis(), a.half());
    let ((bx, bz), (kx, kz)) = (b.axis(), b.half());
    let direct =
        close(ax, bx, tol) && close(az, bz, tol) && close(hx, kx, tol) && close(hz, kz, tol);
    let flipped =
        close(ax, bx, tol) && close(az, -bz, tol) && close(hx, kz, tol) && close(hz, kx, tol);
    direct || (close(az.abs(), ax, 2.0 * tol) && flipped)
}

#[test]
fn box_turn_classifies() {
    let half = v(1.0, 1.0, 1.0);
    // 30° about Y: X goes to (cos, 0, -sin).
    let m = yaw_matrix(
        core::f32::consts::FRAC_PI_6,
        v(1.0, 1.0, 1.0),
        v(3.0, 0.0, 1.0),
    );
    let y = yawed(box_turn(&m, half));
    let (ax, az) = y.axis();
    assert!(
        close(ax, 0.8660, 2e-3) && close(az, -0.5000, 2e-3),
        "{ax} {az}"
    );
    assert!(!y.is_none());
    // Quarter turns: sin(π) of the core is ~1e-6, not 0.
    for rot in [
        0.0,
        core::f32::consts::FRAC_PI_2,
        core::f32::consts::PI,
        -1.570_796_4,
    ] {
        let m = yaw_matrix(rot, v(1.0, 1.0, 1.0), Vec3::ZERO);
        assert_eq!(box_turn(&m, half), BoxTurn::Aligned, "rot {rot}");
    }
    // Pitch and roll.
    let m = Mat34::from_rotation_scale_translation(v(0.29, 0.0, 0.0), v(1.0, 1.0, 1.0), Vec3::ZERO);
    assert_eq!(box_turn(&m, half), BoxTurn::Tilted);
    let m = Mat34::from_rotation_scale_translation(v(0.0, 0.5, 0.2), v(1.0, 1.0, 1.0), Vec3::ZERO);
    assert_eq!(box_turn(&m, half), BoxTurn::Tilted);
    // A yawed child under a parent scaled (2, 1, 1): sheared.
    let parent = yaw_matrix(0.0, v(2.0, 1.0, 1.0), Vec3::ZERO);
    let child = yaw_matrix(core::f32::consts::FRAC_PI_6, v(1.0, 1.0, 1.0), Vec3::ZERO);
    assert_eq!(box_turn(&parent.mul(&child), half), BoxTurn::Sheared);
    // Its halves are the collider's times the columns' lengths.
    let m = yaw_matrix(core::f32::consts::FRAC_PI_6, v(3.0, 1.0, 0.5), Vec3::ZERO);
    let (hx, hz) = yawed(box_turn(&m, half)).half();
    assert!(close(hx, 3.0, 5e-3) && close(hz, 0.5, 5e-3), "{hx} {hz}");
    // A mirror needs nothing: the box is symmetric.
    let m = yaw_matrix(core::f32::consts::FRAC_PI_6, v(-1.0, 1.0, 1.0), Vec3::ZERO);
    let (hx, hz) = yawed(box_turn(&m, half)).half();
    assert!(close(hx, 1.0, 1e-3) && close(hz, 1.0, 1e-3));
    // A flat or collapsed box is not a turn.
    let m = yaw_matrix(core::f32::consts::FRAC_PI_6, v(1.0, 1.0, 0.0), Vec3::ZERO);
    assert_eq!(box_turn(&m, half), BoxTurn::Tilted);
}

#[test]
fn turns_fold_to_one_form() {
    let half = v(2.0, 1.0, 0.5);
    let at = |deg: f32| {
        let m = yaw_matrix(deg.to_radians(), v(1.0, 1.0, 1.0), Vec3::ZERO);
        box_turn(&m, half)
    };
    let base = yawed(at(30.0));
    for deg in [120.0, 210.0, 300.0] {
        let y = yawed(at(deg));
        let (bx, bz) = base.half();
        let (hx, hz) = y.half();
        let swapped = deg == 120.0 || deg == 300.0;
        let want = if swapped { (bz, bx) } else { (bx, bz) };
        assert!(
            close(y.axis().0, base.axis().0, 2e-4)
                && close(y.axis().1, base.axis().1, 2e-4)
                && close(hx, want.0, 2e-4)
                && close(hz, want.1, 2e-4),
            "{deg}: {y:?} vs {base:?}"
        );
    }
    // Canonical for every angle: ax > 0 and |az| <= ax (quarter turns are
    // `Aligned`: nothing to check).
    for deg in 0..360 {
        let s = Solid::yawed(v(0.0, 1.0, 0.0), half, (deg as f32).to_radians(), 1);
        if s.is_yawed() {
            let (ax, az) = s.yaw.axis();
            assert!(ax > 0.0 && az.abs() <= ax, "{deg}°: {ax} {az}");
            let (hx, hz) = s.yaw.half();
            assert!(hx > 0.0 && hz > 0.0);
        } else {
            assert_eq!(deg % 90, 0, "{deg}° is not a quarter turn but is aligned");
        }
    }
    // 45° and 225° are one box, −45° and 135° another (tolerating the fold).
    let (a, b) = (yawed(at(45.0)), yawed(at(225.0)));
    assert!(same_box(&a, &b, 2e-4), "{a:?} {b:?}");
    let (a, b) = (yawed(at(-45.0)), yawed(at(135.0)));
    assert!(same_box(&a, &b, 2e-4), "{a:?} {b:?}");
    // And they are two boxes: a box at 45° is not the one at −45°.
    let (a, b) = (yawed(at(45.0)), yawed(at(-45.0)));
    assert!(!same_box(&a, &b, 2e-4));
}

#[test]
fn a_quarter_turn_is_an_aligned_box_with_the_halves_swapped() {
    let s = Solid::yawed(
        v(1.0, 1.0, 2.0),
        v(2.0, 1.0, 0.5),
        core::f32::consts::FRAC_PI_2,
        1,
    );
    assert!(!s.is_yawed());
    assert_eq!(
        s.aabb,
        Aabb::from_center_half(v(1.0, 1.0, 2.0), v(0.5, 1.0, 2.0))
    );
    let s = Solid::yawed(v(0.0, 0.0, 0.0), v(2.0, 1.0, 0.5), 0.0, 1);
    assert_eq!(
        s,
        Solid::new(Aabb::from_center_half(Vec3::ZERO, v(2.0, 1.0, 0.5)), 1)
    );
}

#[test]
fn bounds_are_todays() {
    let mut r = Rng(0xC0FFEE);
    for i in 0..200 {
        let half = v(r.range(0.2, 3.0), r.range(0.2, 2.0), r.range(0.2, 3.0));
        let col = Collider {
            shape: Shape::Box { half },
            offset: v(r.range(-1.0, 1.0), r.range(-1.0, 1.0), r.range(-1.0, 1.0)),
            trigger: i % 5 == 0,
            layer: 1,
            one_way: i % 7 == 0 && i % 5 != 0,
        };
        // Any angle off the quarter turns, a scale on every axis.
        let deg = (i % 4) as f32 * 90.0 + r.range(5.0, 85.0);
        let scale = v(r.range(0.5, 2.0), r.range(0.5, 2.0), r.range(0.5, 2.0));
        let m = yaw_matrix(
            deg.to_radians(),
            scale,
            v(r.range(-9.0, 9.0), r.range(-2.0, 2.0), r.range(-9.0, 9.0)),
        );
        let s = if col.trigger {
            col.world_trigger(&m)
        } else {
            col.world_solid(&m)
        }
        .unwrap();
        let bounds = col.world_aabb(&m);
        assert_eq!(s.aabb, bounds, "collider {i}");
        assert!(s.is_yawed(), "collider {i} at {deg}°");
        // Every corner of the turned box is inside the bounds.
        let c = s.aabb.center();
        let (ax, az) = s.yaw.axis();
        let (hx, hz) = s.yaw.half();
        let hy = s.aabb.half().y;
        for sx in [-1.0f32, 1.0] {
            for sz in [-1.0f32, 1.0] {
                for sy in [-1.0f32, 1.0] {
                    let p = v(
                        c.x + sx * hx * ax - sz * hz * az,
                        c.y + sy * hy,
                        c.z + sx * hx * az + sz * hz * ax,
                    );
                    let grown = Aabb::new(
                        bounds.min - v(1e-4, 1e-4, 1e-4),
                        bounds.max + v(1e-4, 1e-4, 1e-4),
                    );
                    assert!(grown.contains(p), "collider {i}: {p:?} outside {bounds:?}");
                }
            }
        }
    }
}

#[test]
fn colliders_carry_the_turn_only_when_it_is_exact() {
    let half = v(2.0, 1.0, 0.5);
    let boxc = Collider::solid_box(half);
    let yawm = yaw_matrix(core::f32::consts::FRAC_PI_6, v(1.0, 1.0, 1.0), Vec3::ZERO);
    assert!(boxc.world_solid(&yawm).unwrap().is_yawed());
    let trig = Collider {
        trigger: true,
        ..boxc
    };
    assert!(trig.world_trigger(&yawm).unwrap().is_yawed());
    let one_way = Collider {
        one_way: true,
        ..boxc
    };
    let s = one_way.world_solid(&yawm).unwrap();
    assert!(s.is_yawed());
    assert_eq!(s.kind, trino_core::physics::SurfaceKind::OneWay);
    // A tilted box, a sphere and an aligned box are not turned.
    let tilt =
        Mat34::from_rotation_scale_translation(v(0.29, 0.5, 0.0), v(1.0, 1.0, 1.0), Vec3::ZERO);
    assert!(!boxc.world_solid(&tilt).unwrap().is_yawed());
    let sphere = Collider {
        shape: Shape::Sphere { radius: 1.0 },
        ..boxc
    };
    assert!(!sphere.world_solid(&yawm).unwrap().is_yawed());
    assert!(!boxc.world_solid(&Mat34::IDENTITY).unwrap().is_yawed());
    let quarter = yaw_matrix(core::f32::consts::FRAC_PI_2, v(1.0, 1.0, 1.0), Vec3::ZERO);
    let s = boxc.world_solid(&quarter).unwrap();
    assert!(!s.is_yawed() && s.aabb == boxc.world_aabb(&quarter));
}

#[test]
fn solid_grew_to_44_bytes() {
    assert_eq!(core::mem::size_of::<Solid>(), 44);
    assert_eq!(core::mem::size_of::<Yaw>(), 16);
}
