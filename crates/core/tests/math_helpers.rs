//! The core's rotation and vector helpers through the public API (issue #183).
//! Every expected value is derived by hand from the definition and the
//! working is in the test; none was recorded from the code. The scalar helpers
//! are tested next to their code (`crates/core/src/scalar.rs`).

use core::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use trino_core::scalar::{DEG_TO_RAD, sign};
use trino_core::{EulerOrder, Mat34, Quat, Vec3};

const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);
const ALL_ORDERS: [EulerOrder; 6] = [
    EulerOrder::Xyz,
    EulerOrder::Xzy,
    EulerOrder::Yxz,
    EulerOrder::Yzx,
    EulerOrder::Zxy,
    EulerOrder::Zyx,
];

fn near(a: f32, b: f32, tol: f32, what: &str) {
    assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
}

fn near_v(a: Vec3, b: Vec3, tol: f32, what: &str) {
    assert!(
        (a.x - b.x).abs() <= tol && (a.y - b.y).abs() <= tol && (a.z - b.z).abs() <= tol,
        "{what}: {a:?} vs {b:?}"
    );
}

fn near_q(a: Quat, b: Quat, tol: f32, what: &str) {
    // q and -q are one rotation.
    let s = if a.dot(b) < 0.0 { -1.0 } else { 1.0 };
    assert!(
        (a.x - s * b.x).abs() <= tol
            && (a.y - s * b.y).abs() <= tol
            && (a.z - s * b.z).abs() <= tol
            && (a.w - s * b.w).abs() <= tol,
        "{what}: {a:?} vs {b:?}"
    );
}

// ---------------------------------------------------------------- Quat ----

#[test]
fn angle_axis_is_half_the_angle_in_the_vector_part() {
    // 90 degrees about Y: (0, sin 45, 0, cos 45) = (0, 0.70710678, 0, 0.70710678).
    let h = core::f32::consts::FRAC_1_SQRT_2;
    near_q(
        Quat::angle_axis(FRAC_PI_2, Y),
        Quat::new(0.0, h, 0.0, h),
        1e-6,
        "90 about Y",
    );
    // The axis is normalized: (0, 5, 0) is Y.
    near_q(
        Quat::angle_axis(FRAC_PI_2, Vec3::new(0.0, 5.0, 0.0)),
        Quat::new(0.0, h, 0.0, h),
        1e-6,
        "long axis",
    );
    // Half a turn about X: (1, 0, 0, 0).
    near_q(
        Quat::angle_axis(PI, X),
        Quat::new(1.0, 0.0, 0.0, 0.0),
        1e-6,
        "180 about X",
    );
    // No angle and no axis are the identity.
    assert_eq!(Quat::angle_axis(0.0, Z), Quat::IDENTITY);
    assert_eq!(Quat::angle_axis(1.0, Vec3::ZERO), Quat::IDENTITY);
}

#[test]
fn rotate_applies_the_rotation() {
    // About Y by +90 degrees, +Z goes to +X (Ry: (x, z) -> (x cos + z sin, -x sin + z cos)).
    near_v(Quat::angle_axis(FRAC_PI_2, Y).rotate(Z), X, 1e-6, "Z to X");
    // About X by 180 degrees, +Y goes to -Y.
    near_v(
        Quat::angle_axis(PI, X).rotate(Y),
        Vec3::new(0.0, -1.0, 0.0),
        1e-6,
        "Y to -Y",
    );
    // About Z by 90 degrees, +X goes to +Y.
    near_v(Quat::angle_axis(FRAC_PI_2, Z).rotate(X), Y, 1e-6, "X to Y");
    // The identity leaves a vector alone, and the axis is fixed.
    let v = Vec3::new(1.0, -2.0, 3.0);
    assert_eq!(Quat::IDENTITY.rotate(v), v);
    near_v(Quat::angle_axis(1.1, Y).rotate(Y), Y, 1e-6, "the axis");
    // It agrees with the matrix path for an arbitrary rotation.
    let q = Quat::angle_axis(0.7, Vec3::new(1.0, 2.0, -1.0));
    let m = Mat34::from_trs(Vec3::ZERO, q, Vec3::ONE);
    near_v(q.rotate(v), m.transform_dir(v), 2e-6, "rotate vs from_trs");
}

#[test]
fn euler_orders_compose_about_the_fixed_axes() {
    let e = Vec3::new(FRAC_PI_2, FRAC_PI_2, FRAC_PI_2);
    // Unity's order, Z then X then Y. For +Y: Rz90 -> (-1, 0, 0); Rx90 leaves
    // it; Ry90: (x cos + z sin, y, -x sin + z cos) = (0, 0, 1).
    near_v(
        Quat::from_euler(EulerOrder::Zxy, e).rotate(Y),
        Z,
        1e-6,
        "Zxy on Y",
    );
    // For +X: Rz90 -> (0, 1, 0); Rx90 -> (0, 0, 1); Ry90 -> (1, 0, 0).
    near_v(
        Quat::from_euler(EulerOrder::Zxy, e).rotate(X),
        X,
        1e-6,
        "Zxy on X",
    );
    // X first, then Y, then Z. For +Y: Rx90 -> (0, 0, 1); Ry90 -> (1, 0, 0);
    // Rz90 -> (0, 1, 0).
    near_v(
        Quat::from_euler(EulerOrder::Xyz, e).rotate(Y),
        Y,
        1e-6,
        "Xyz on Y",
    );
    // For +X: Rx90 leaves it; Ry90 -> (0, 0, -1); Rz90 leaves it.
    near_v(
        Quat::from_euler(EulerOrder::Xyz, e).rotate(X),
        Vec3::new(0.0, 0.0, -1.0),
        1e-6,
        "Xyz on X",
    );
    // One axis at a time, every order is that axis's rotation.
    for o in ALL_ORDERS {
        near_q(
            Quat::from_euler(o, Vec3::new(0.0, 0.6, 0.0)),
            Quat::angle_axis(0.6, Y),
            1e-6,
            "single axis",
        );
        assert_eq!(Quat::from_euler(o, Vec3::ZERO), Quat::IDENTITY);
    }
}

#[test]
fn the_xyz_order_is_the_matrix_paths_euler() {
    let rot = Vec3::new(0.3, -0.7, 1.2);
    let q = Quat::from_euler(EulerOrder::Xyz, rot);
    let a = Mat34::from_trs(Vec3::ZERO, q, Vec3::ONE);
    let b = Mat34::from_rotation_scale_translation(rot, Vec3::ONE, Vec3::ZERO);
    for r in 0..3 {
        for c in 0..3 {
            // The matrix path uses the raster's coarse sin/cos (2e-3).
            near(a.m[r][c], b.m[r][c], 4e-3, "matrix element");
        }
    }
}

#[test]
fn to_euler_inverts_from_euler_in_every_order() {
    // Angles inside the canonical ranges (the middle one within +-pi/2, away
    // from the lock), in every order.
    let grid = [-2.8f32, -1.0, 0.0, 0.4, 2.2, 3.0];
    let mids = [-1.4f32, -0.5, 0.0, 0.9, 1.4];
    for o in ALL_ORDERS {
        let [_, j, _] = o.axes();
        for &a in &grid {
            for &m in &mids {
                for &c in &grid {
                    let mut ang = [0.0f32; 3];
                    let [i, _, k] = o.axes();
                    (ang[i], ang[j], ang[k]) = (a, m, c);
                    let e = Vec3::new(ang[0], ang[1], ang[2]);
                    let back = Quat::from_euler(o, e).to_euler(o);
                    near_v(back, e, 3e-5, "angles");
                }
            }
        }
    }
}

#[test]
fn to_euler_survives_gimbal_lock_and_any_rotation() {
    for o in ALL_ORDERS {
        let [i, j, k] = o.axes();
        for lock in [FRAC_PI_2, -FRAC_PI_2] {
            let mut ang = [0.0f32; 3];
            (ang[i], ang[j], ang[k]) = (0.8, lock, -0.3);
            let q = Quat::from_euler(o, Vec3::new(ang[0], ang[1], ang[2]));
            let e = q.to_euler(o);
            // The first axis is given up (0) and the third takes the rotation:
            // the same rotation comes back out.
            let a = [e.x, e.y, e.z];
            assert_eq!(a[i], 0.0, "{o:?} first angle at the lock");
            near_q(Quat::from_euler(o, e), q, 2e-5, "rotation at the lock");
        }
    }
    // Close to the lock the angles are still found (the middle one from the
    // two entries that carry its cosine), and the rotation is the same one to
    // within what f32 can say there: the entries have 6e-8 of noise, divided by
    // a cosine of 1e-4 and under, so the worst case is a few 1e-4 radians (0.02
    // degrees), on either side of the 3e-4 where the lock branch takes over.
    for o in ALL_ORDERS {
        let [i, j, k] = o.axes();
        for off in [1e-2f32, 1e-3, 2e-4, 3e-5] {
            for sgn in [1.0f32, -1.0] {
                let mut ang = [0.0f32; 3];
                (ang[i], ang[j], ang[k]) = (0.8, sgn * (FRAC_PI_2 - off), -0.3);
                let q = Quat::from_euler(o, Vec3::new(ang[0], ang[1], ang[2]));
                near_q(Quat::from_euler(o, q.to_euler(o)), q, 6e-4, "near the lock");
            }
        }
    }
    // Any rotation round-trips as a rotation, in every order.
    for o in ALL_ORDERS {
        for n in 1..40 {
            // Axes from integer recipes, not the platform's sin and cos, so
            // the inputs are the same bits on every host.
            let ax = Vec3::new(
                ((n * 7) % 11) as f32 * 0.2 - 1.0,
                ((n * 5) % 13) as f32 * 0.15 - 0.9,
                ((n * 3) % 7) as f32 * 0.3 - 0.85,
            );
            let q = Quat::angle_axis(n as f32 * 0.31, ax);
            near_q(Quat::from_euler(o, q.to_euler(o)), q, 5e-5, "round trip");
        }
    }
}

#[test]
fn look_rotation_points_forward_with_up_overhead() {
    near_q(Quat::look_rotation(Z, Y), Quat::IDENTITY, 1e-6, "forward Z");
    // Forward +X with up +Y is a quarter turn about Y (it takes +Z to +X).
    near_q(
        Quat::look_rotation(X, Y),
        Quat::angle_axis(FRAC_PI_2, Y),
        1e-6,
        "forward X",
    );
    // Forward +Z with up +X: local right is up x forward = X x Z = -Y and
    // local up is X, which is a quarter turn about Z the other way (-90 degrees
    // takes +Y to +X).
    let q = Quat::look_rotation(Z, X);
    near_q(q, Quat::angle_axis(-FRAC_PI_2, Z), 1e-6, "up X");
    near_v(q.rotate(Y), X, 1e-6, "local up lands on X");
    near_v(q.rotate(Z), Z, 1e-6, "forward kept");
    // The forward is scale-free, and a tilted forward still maps +Z to it.
    let f = Vec3::new(2.0, 1.0, -3.0);
    let q = Quat::look_rotation(f * 5.0, Y);
    near_v(q.rotate(Z), f.normalized(), 2e-6, "tilted");
    // The up vector's component along forward is ignored: local up stays on
    // the up side.
    assert!(q.rotate(Y).dot(Y) > 0.0);
    // Up along forward still gives a valid rotation; nothing at all, identity.
    let q = Quat::look_rotation(Z, Z);
    near_v(q.rotate(Z), Z, 2e-6, "degenerate up");
    near(q.dot(q), 1.0, 1e-5, "unit");
    assert_eq!(Quat::look_rotation(Vec3::ZERO, Y), Quat::IDENTITY);
}

#[test]
fn from_to_takes_one_direction_to_the_other() {
    near_q(
        Quat::from_to(X, Y),
        Quat::angle_axis(FRAC_PI_2, Z),
        1e-6,
        "X to Y",
    );
    near_v(Quat::from_to(X, Y).rotate(X), Y, 1e-6, "applied");
    // Lengths do not matter.
    near_v(
        Quat::from_to(Vec3::new(2.0, 0.0, 0.0), Vec3::new(0.0, 3.0, 0.0)).rotate(X),
        Y,
        1e-6,
        "scaled",
    );
    assert_eq!(Quat::from_to(Z, Z), Quat::IDENTITY);
    // Opposite directions: half a turn about a perpendicular axis.
    let q = Quat::from_to(X, Vec3::new(-1.0, 0.0, 0.0));
    near_v(q.rotate(X), Vec3::new(-1.0, 0.0, 0.0), 1e-6, "flip");
    near(q.w, 0.0, 1e-6, "half a turn");
    near(q.x, 0.0, 1e-6, "axis perpendicular to X");
    near(q.dot(q), 1.0, 1e-5, "unit");
    // A general pair.
    let (a, b) = (Vec3::new(1.0, 2.0, 3.0), Vec3::new(-2.0, 0.5, 1.0));
    near_v(
        Quat::from_to(a, b).rotate(a.normalized()),
        b.normalized(),
        3e-6,
        "general",
    );
    assert_eq!(Quat::from_to(Vec3::ZERO, X), Quat::IDENTITY);
    assert_eq!(Quat::from_to(X, Vec3::ZERO), Quat::IDENTITY);
}

#[test]
fn inverse_undoes_the_rotation_even_when_not_unit() {
    // (0, 0, 0, 2): conjugate (0, 0, 0, 2) over 4 = (0, 0, 0, 0.5), exactly.
    assert_eq!(
        Quat::new(0.0, 0.0, 0.0, 2.0).inverse(),
        Quat::new(0.0, 0.0, 0.0, 0.5)
    );
    // (1, 2, 3, 4): norm squared 30, so (-1, -2, -3, 4) / 30.
    let q = Quat::new(1.0, 2.0, 3.0, 4.0);
    near_q(
        q.inverse(),
        Quat::new(-1.0 / 30.0, -2.0 / 30.0, -3.0 / 30.0, 4.0 / 30.0),
        1e-7,
        "(1,2,3,4)",
    );
    near_q(q.inverse() * q, Quat::IDENTITY, 1e-6, "product");
    let u = Quat::angle_axis(0.9, Vec3::new(1.0, 1.0, 0.0));
    near_v(u.inverse().rotate(u.rotate(Z)), Z, 2e-6, "undo");
    assert_eq!(Quat::new(0.0, 0.0, 0.0, 0.0).inverse(), Quat::IDENTITY);
}

#[test]
fn angle_is_the_size_of_the_turn_between_two_rotations() {
    let ay = |deg: f32| Quat::angle_axis(deg * DEG_TO_RAD, Y);
    near(Quat::IDENTITY.angle(Quat::IDENTITY), 0.0, 1e-6, "same");
    near(
        Quat::IDENTITY.angle(Quat::angle_axis(1.0, Z)),
        1.0,
        1e-6,
        "1 radian",
    );
    near(
        ay(30.0).angle(ay(100.0)),
        70.0 * DEG_TO_RAD,
        2e-6,
        "30 to 100",
    );
    near(
        ay(100.0).angle(ay(30.0)),
        70.0 * DEG_TO_RAD,
        2e-6,
        "symmetric",
    );
    near(
        Quat::IDENTITY.angle(Quat::angle_axis(PI, X)),
        PI,
        1e-6,
        "half a turn",
    );
    // q and -q are the same rotation; a long way round is the short one.
    let q = Quat::angle_axis(0.8, X);
    near(
        q.angle(Quat::new(-q.x, -q.y, -q.z, -q.w)),
        0.0,
        1e-6,
        "negated",
    );
    near(
        Quat::IDENTITY.angle(ay(300.0)),
        60.0 * DEG_TO_RAD,
        2e-6,
        "300 is 60",
    );
    // A tiny turn is not lost to acos' flat top.
    near(
        Quat::IDENTITY.angle(Quat::angle_axis(1e-4, Y)),
        1e-4,
        1e-8,
        "tiny",
    );
    // Not unit: scale does not change the angle.
    let big = Quat::new(0.0, 4.0 * ay(40.0).y, 0.0, 4.0 * ay(40.0).w);
    near(Quat::IDENTITY.angle(big), 40.0 * DEG_TO_RAD, 2e-6, "scaled");
}

#[test]
fn slerp_turns_at_a_constant_speed_along_the_short_arc() {
    let a = Quat::IDENTITY;
    let b = Quat::angle_axis(FRAC_PI_2, Y);
    near_q(a.slerp(b, 0.0), a, 1e-6, "t = 0");
    near_q(a.slerp(b, 1.0), b, 1e-6, "t = 1");
    // Half way is half the angle.
    near_q(
        a.slerp(b, 0.5),
        Quat::angle_axis(FRAC_PI_4, Y),
        1e-6,
        "half",
    );
    // Constant angular speed: a quarter of the way turns a quarter of the angle.
    for t in [0.1f32, 0.25, 0.7, 0.9] {
        let m = a.slerp(b, t);
        near(a.angle(m), t * FRAC_PI_2, 2e-6, "angle from the start");
        near(m.dot(m), 1.0, 1e-6, "unit");
    }
    // The other sign of b is the same rotation and the same path.
    let nb = Quat::new(-b.x, -b.y, -b.z, -b.w);
    near_q(a.slerp(nb, 0.25), a.slerp(b, 0.25), 1e-6, "negated b");
    // The short way round: 350 -> 10 degrees passes through 0, not 180.
    let r350 = Quat::angle_axis(350.0 * DEG_TO_RAD, Y);
    let r10 = Quat::angle_axis(10.0 * DEG_TO_RAD, Y);
    near_q(r350.slerp(r10, 0.5), Quat::IDENTITY, 2e-6, "through zero");
    // Clamped: past 1 stops at b. Unclamped keeps turning: twice the angle.
    near_q(a.slerp(b, 3.0), b, 1e-6, "clamped high");
    near_q(a.slerp(b, -2.0), a, 1e-6, "clamped low");
    near_q(
        a.slerp_unclamped(b, 2.0),
        Quat::angle_axis(PI, Y),
        1e-6,
        "unclamped 2",
    );
    near_q(
        a.slerp_unclamped(b, -1.0),
        Quat::angle_axis(-FRAC_PI_2, Y),
        1e-6,
        "unclamped -1",
    );
    // Equal and nearly equal rotations do not divide by a zero sine.
    let q = Quat::angle_axis(0.7, Z);
    near_q(q.slerp(q, 0.3), q, 1e-6, "same");
    let close = Quat::angle_axis(0.7 + 1e-5, Z);
    near_q(
        q.slerp(close, 0.5),
        Quat::angle_axis(0.7 + 5e-6, Z),
        1e-6,
        "close",
    );
    // Not unit inputs are normalized.
    near_q(
        Quat::new(0.0, 0.0, 0.0, 3.0).slerp(Quat::new(0.0, 5.0 * b.y, 0.0, 5.0 * b.w), 0.5),
        Quat::angle_axis(FRAC_PI_4, Y),
        2e-6,
        "scaled",
    );
}

// ---------------------------------------------------------------- Vec3 ----

#[test]
fn project_on_plane_removes_the_normal_component() {
    // The plane y = 0: the y part goes.
    assert_eq!(
        Vec3::new(1.0, 2.0, 3.0).project_on_plane(Y),
        Vec3::new(1.0, 0.0, 3.0)
    );
    // The normal's length does not matter.
    assert_eq!(
        Vec3::new(1.0, 2.0, 3.0).project_on_plane(Vec3::new(0.0, 2.0, 0.0)),
        Vec3::new(1.0, 0.0, 3.0)
    );
    // n = (1, 1, 0), v = (2, 0, 0): v . n = 2, n . n = 2, so v - n = (1, -1, 0).
    assert_eq!(
        Vec3::new(2.0, 0.0, 0.0).project_on_plane(Vec3::new(1.0, 1.0, 0.0)),
        Vec3::new(1.0, -1.0, 0.0)
    );
    // A vector in the plane is unchanged, and a degenerate normal does nothing.
    assert_eq!(X.project_on_plane(Y), X);
    let v = Vec3::new(4.0, 5.0, 6.0);
    assert_eq!(v.project_on_plane(Vec3::ZERO), v);
    // What is left is perpendicular to the normal.
    let n = Vec3::new(0.3, -1.0, 0.8);
    near(v.project_on_plane(n).dot(n), 0.0, 1e-5, "perpendicular");
}

#[test]
fn signed_angle_follows_the_axis() {
    near(X.signed_angle(Y, Z), FRAC_PI_2, 1e-6, "X to Y about Z");
    near(Y.signed_angle(X, Z), -FRAC_PI_2, 1e-6, "Y to X about Z");
    near(
        X.signed_angle(Y, Vec3::new(0.0, 0.0, -1.0)),
        -FRAC_PI_2,
        1e-6,
        "axis flipped",
    );
    near(
        X.signed_angle(Vec3::new(1.0, 1.0, 0.0), Z),
        FRAC_PI_4,
        1e-6,
        "45 degrees",
    );
    near(
        X.signed_angle(Vec3::new(-1.0, 1.0, 0.0), Z),
        3.0 * FRAC_PI_4,
        1e-6,
        "135 degrees",
    );
    near(X.signed_angle(X, Z), 0.0, 1e-7, "same");
    near(
        X.signed_angle(Vec3::new(2.0, 0.0, 0.0), Z),
        0.0,
        1e-7,
        "same direction, longer",
    );
    // Opposite vectors have no side: the sign of zero is + (Mathf.Sign(0) is 1).
    near(
        X.signed_angle(Vec3::new(-1.0, 0.0, 0.0), Z),
        PI,
        1e-6,
        "opposite",
    );
    // A zero vector has no angle.
    assert_eq!(Vec3::ZERO.signed_angle(X, Z), 0.0);
    // A tiny angle is exact, and the length of the vectors is irrelevant.
    near(
        X.signed_angle(Vec3::new(1.0, 1e-4, 0.0), Z),
        1e-4,
        1e-9,
        "tiny",
    );
    near(
        (X * 7.0).signed_angle(Vec3::new(0.0, 0.2, 0.0), Z),
        FRAC_PI_2,
        1e-6,
        "scaled",
    );
    // The convention the docs name.
    assert_eq!((sign(0.0), sign(-0.0)), (1.0, 1.0));
}

#[test]
fn clamp_magnitude_shortens_only_what_is_too_long() {
    let v = Vec3::new(3.0, 4.0, 0.0); // length 5
    assert_eq!(v.clamp_magnitude(10.0), v);
    assert_eq!(v.clamp_magnitude(5.0), v);
    near_v(
        v.clamp_magnitude(2.5),
        Vec3::new(1.5, 2.0, 0.0),
        2e-6,
        "half",
    );
    near_v(
        v.clamp_magnitude(1.0),
        Vec3::new(0.6, 0.8, 0.0),
        2e-6,
        "unit",
    );
    assert_eq!(v.clamp_magnitude(0.0), Vec3::ZERO);
    assert_eq!(v.clamp_magnitude(-3.0), Vec3::ZERO);
    assert_eq!(Vec3::ZERO.clamp_magnitude(2.0), Vec3::ZERO);
}

/// A normal stays square to its surface under any matrix (issue #222): the
/// plane x + y = 1 stretched three times along Y is x + y/3 = 1, whose normal
/// is (3, 1, 0)/√10; the sheet y = z with x mirrored keeps its normal.
#[test]
fn normals_follow_the_surface_and_not_the_matrix() {
    let scale = |x, y, z| {
        Mat34::from_trs(
            Vec3::new(5.0, -2.0, 1.0),
            Quat::IDENTITY,
            Vec3::new(x, y, z),
        )
    };
    let tall = scale(1.0, 3.0, 1.0);
    let n = tall.transform_normal(Vec3::new(1.0, 1.0, 0.0)).normalized();
    near_v(
        n,
        Vec3::new(3.0, 1.0, 0.0) * (1.0 / 10f32.sqrt()),
        1e-4,
        "tall",
    );
    // Sheared by y += 2x, the plane x = 1 is still x = 1; the ground y = 0
    // becomes y = 2x, square to (-2, 1, 0).
    let mut shear = Mat34::IDENTITY;
    shear.m[1][0] = 2.0;
    near_v(shear.transform_normal(X).normalized(), X, 1e-4, "wall");
    near_v(
        shear.transform_normal(Y).normalized(),
        Vec3::new(-2.0, 1.0, 0.0) * (1.0 / 5f32.sqrt()),
        1e-4,
        "ground",
    );
    // A mirror turns the normal with the surface, never inward.
    let v = Vec3::new(1.0, 1.0, 0.0);
    near_v(
        scale(-1.0, 1.0, 1.0).transform_normal(v),
        Vec3::new(-1.0, 1.0, 0.0),
        1e-3,
        "mirror",
    );
    near_v(
        scale(-1.0, -1.0, -1.0).transform_normal(v),
        v * -1.0,
        1e-3,
        "three mirrors",
    );
    // Flattened: along the axis that is left, not NaN.
    let flat = scale(1.0, 0.0, 1.0);
    near_v(flat.transform_normal(Y + X).normalized(), Y, 1e-4, "flat");
    assert_eq!(scale(0.0, 0.0, 0.0).transform_normal(X), Vec3::ZERO);
}

#[test]
fn a_matrix_says_whether_it_mirrors_and_keeps_shapes() {
    let turn = Quat::from_euler(EulerOrder::Zxy, Vec3::new(0.4, 1.1, -0.7));
    let m = |x, y, z| Mat34::from_trs(Vec3::ONE, turn, Vec3::new(x, y, z));
    for (s, mirrors, uniform) in [
        ([1.0, 1.0, 1.0], false, true),
        ([-1.0, 1.0, 1.0], true, true),
        ([-1.0, -1.0, 1.0], false, true),
        ([-2.0, -2.0, -2.0], true, true),
        ([1.0, 3.0, 1.0], false, false),
        ([1.0, 3.0, -1.0], true, false),
        ([1.0, 1.05, 1.0], false, false),
        ([0.0, 1.0, 1.0], false, false),
    ] {
        let m = m(s[0], s[1], s[2]);
        assert_eq!(m.mirrors(), mirrors, "{s:?}");
        assert_eq!(m.is_uniform(), uniform, "{s:?}");
        assert_eq!(m.is_orthogonal(), s[0] != 0.0, "{s:?}");
    }
    let mut shear = Mat34::IDENTITY;
    shear.m[0][1] = 0.1;
    assert!(!shear.is_orthogonal() && !shear.is_uniform());
    // Each pair of axes answers for its own lengths: a long or a wide box
    // under a stretched parent leans on its short side (parent, turn, child).
    for (p, deg, c) in [
        ([1.5, 1.0, 1.0], 30f32, [10.0, 0.5, 1.0]),
        ([3.0, 1.0, 1.0], 30.0, [30.0, 1.0, 1.0]),
        ([2.0, 1.0, 1.0], 45.0, [40.0, 0.5, 40.0]),
    ] {
        let turn = Quat::from_euler(EulerOrder::Zxy, Vec3::new(0.0, 0.0, deg.to_radians()));
        let child = Mat34::from_trs(Vec3::ZERO, turn, Vec3::new(c[0], c[1], c[2]));
        let m =
            Mat34::from_trs(Vec3::ZERO, Quat::IDENTITY, Vec3::new(p[0], p[1], p[2])).mul(&child);
        assert!(!m.is_orthogonal() && !m.is_uniform(), "{p:?} {c:?}");
        assert!(child.is_orthogonal(), "{c:?}: only stretched");
        // The reach holds every direction, and isn't far too long.
        let mut far = 0.0f32;
        for k in 0..2000 {
            let a = k as f32 * std::f32::consts::TAU / 2000.0;
            for z in [0.0, 0.5, 1.0f32] {
                let r = (1.0 - z * z).sqrt();
                let d = m.transform_dir(Vec3::new(a.cos() * r, a.sin() * r, z));
                far = far.max(d.dot(d).sqrt());
            }
        }
        let reach = m.max_stretch();
        assert!(
            far <= reach * 1.0001 && reach <= far * 1.74,
            "{far} {reach}"
        );
        assert!((child.max_stretch() - child.max_scale()).abs() < 1e-4);
    }
    // The core's own rotations, coarse as its `sin` is, count as rotations.
    for k in 0..20_000 {
        let a = k as f32 * 0.031;
        let r = Vec3::new(a, a * 0.7, -a * 1.3);
        let m = Mat34::from_rotation_scale_translation(r, Vec3::ONE * 1.7, Vec3::ZERO);
        assert!(m.is_uniform() && !m.mirrors(), "{r:?}");
        // So does an arm's on a body on a turning platform.
        let m = m.mul(&m).mul(&m);
        assert!(m.is_uniform() && !m.mirrors(), "three times {r:?}");
    }
}

/// The one conversion from a scene's angles (issue #327): the rotation
/// `Mat34::from_rotation_scale_translation` approximates, and the same bits
/// wherever it runs.
#[test]
fn from_euler_degrees_is_the_scenes_rotation() {
    for rot in [
        [0.0, 0.0, 0.0],
        [10.0, 20.0, 30.0],
        [-75.0, 90.0, 180.0],
        [721.5, -89.9, 0.01],
    ] {
        let q = Quat::from_euler_degrees(rot);
        let [x, y, z] = rot.map(f32::to_radians);
        let m = Mat34::from_rotation_scale_translation(Vec3::new(x, y, z), Vec3::ONE, Vec3::ZERO);
        for v in [X, Y, Vec3::new(0.0, 0.0, 1.0)] {
            let d = q.rotate(v) - m.transform_dir(v);
            assert!(d.dot(d).sqrt() < 4e-3, "{rot:?}: {d:?}");
        }
    }
    let q = Quat::from_euler_degrees([10.0, 20.0, 30.0]);
    let bits = [q.x, q.y, q.z, q.w].map(f32::to_bits);
    let want = [1_025_258_240, 1_044_503_018, 1_047_857_823, 1_064_540_335];
    assert_eq!(bits, want, "{q:?}");
}
