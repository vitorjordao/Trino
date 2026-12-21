//! Physics 2.2 (issue #181, ADR 0035 §17–§21): a box turned about Y is exact
//! in rays, shape casts, overlaps and triggers, and an overlap has a depth
//! and a direction. Tolerances of tests against analytic numbers are 2e-3:
//! scenes' degrees go through `to_radians` and then the core's `sin`, whose
//! error is ~1e-4. Tests that compare two engine paths use `==`.

use trino_core::physics::{
    self, BoxTurn, CastShape, CellPart, CellWorld, Collider, Shape, TriggerEvent, TriggerPhase,
    TriggerTracker, Yaw, box_turn, build_parts, grids_size, part_count, raycast_solids,
    shape_cast_solids,
};
use trino_core::{Aabb, LAYER_ALL, Mat34, Solid, StaticWorld, Vec3};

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

// ---------------------------------------------------------------- rays ----

/// The box every query test aims at: 4 × 2 × 1 m centred on (0, 1, 0),
/// turned 30°. Its bounds are ±1.982 × 1 × ±1.433.
fn b30() -> Solid {
    Solid::yawed(v(0.0, 1.0, 0.0), v(2.0, 1.0, 0.5), 30.0f32.to_radians(), 1)
}

fn ray(s: &Solid, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
    let h = raycast_solids(o, d, 20.0, LAYER_ALL, core::slice::from_ref(s))?;
    Some((h.t, h.normal))
}

fn near(a: Vec3, b: Vec3, tol: f32) -> bool {
    close(a.x, b.x, tol) && close(a.y, b.y, tol) && close(a.z, b.z, tol)
}

/// The same box as its bounds (what every query saw before Physics 2.2).
fn bounds_of(s: &Solid) -> Solid {
    Solid::new(s.aabb, s.layer)
}

#[test]
fn a_ray_hits_the_real_face() {
    let s = b30();
    assert!(close(s.aabb.half().x, 1.982, 2e-3) && close(s.aabb.half().z, 1.433, 2e-3));
    let (o, d) = (v(-5.0, 1.0, 0.0), v(1.0, 0.0, 0.0));
    let (t, n) = ray(&s, o, d).unwrap();
    assert!(close(t, 4.0, 2e-3), "t = {t}");
    assert!(near(n, v(-0.5, 0.0, -0.866), 2e-3), "normal {n:?}");
    // The same solid as its bounds: a box 0.98 m nearer. The test fails if
    // the turn is ignored.
    let (tb, nb) = ray(&bounds_of(&s), o, d).unwrap();
    assert!(close(tb, 3.018, 2e-3), "t = {tb}");
    assert_eq!(nb, v(-1.0, 0.0, 0.0));
}

#[test]
fn rays_miss_the_empty_corners() {
    let s = b30();
    // The bounds' corner column: the bounds say t = 3, the box says nothing.
    let (o, d) = (v(1.8, 5.0, 1.0), v(0.0, -1.0, 0.0));
    assert!(ray(&s, o, d).is_none());
    assert!(close(ray(&bounds_of(&s), o, d).unwrap().0, 3.0, 1e-6));
    // From +Z the ray runs past the corner and meets the +w face.
    let (t, n) = ray(&s, v(1.8, 1.0, 5.0), v(0.0, 0.0, -1.0)).unwrap();
    assert!(close(t, 5.462, 2e-3), "t = {t}");
    assert!(near(n, v(0.5, 0.0, 0.866), 2e-3), "normal {n:?}");
    // Inside: t 0, a zero normal.
    let (t, n) = ray(&s, v(0.0, 1.0, 0.0), v(1.0, 0.0, 0.0)).unwrap();
    assert_eq!((t, n), (0.0, Vec3::ZERO));
    // Down onto the top: the face is +Y.
    let (t, n) = ray(&s, v(0.3, 6.0, 0.2), v(0.0, -1.0, 0.0)).unwrap();
    assert!(close(t, 4.0, 1e-6) && n == v(0.0, 1.0, 0.0), "{t} {n:?}");
}

/// A brute-force check of the ray test, independent of the frame change:
/// march the ray and test the point against the box's four side planes.
#[test]
fn rays_equal_marching() {
    let s = b30();
    let (ax, az) = s.yaw.axis();
    let (hx, hz) = s.yaw.half();
    let inside = |p: Vec3| {
        let (dx, dz) = (p.x - s.aabb.center().x, p.z - s.aabb.center().z);
        let (u, w) = (dx * ax + dz * az, -dx * az + dz * ax);
        u.abs() <= hx && w.abs() <= hz && p.y >= s.aabb.min.y && p.y <= s.aabb.max.y
    };
    let mut r = Rng(77);
    let mut hits = 0;
    for _ in 0..400 {
        let o = v(r.range(-6.0, 6.0), r.range(-1.0, 3.0), r.range(-6.0, 6.0));
        let aim = v(r.range(-2.5, 2.5), r.range(0.0, 2.0), r.range(-2.0, 2.0));
        let d = (aim - o).normalized();
        if inside(o) {
            continue;
        }
        let want = {
            let step = 1e-3;
            let mut t = 0.0;
            loop {
                if t > 20.0 {
                    break None;
                }
                if inside(o + d * t) {
                    break Some(t);
                }
                t += step;
            }
        };
        let got = ray(&s, o, d).map(|h| h.0);
        match (got, want) {
            (Some(g), Some(w)) => {
                assert!(g <= w + 1e-3 && w - g < 4e-3, "{o:?} {d:?}: {g} vs {w}");
                hits += 1;
            }
            (None, None) => {}
            (g, w) => panic!("{o:?} {d:?}: engine {g:?}, marching {w:?}"),
        }
    }
    assert!(hits > 150, "rays must hit: {hits}");
}

// ------------------------------------------------------------ triggers ----

fn blank_event() -> TriggerEvent {
    TriggerEvent {
        body: 0,
        trigger: 0,
        phase: TriggerPhase::Stay,
    }
}

const T45_FRAMES: [(f32, f32); 4] = [(1.3, 1.3), (0.5, 0.5), (0.0, 0.0), (-1.3, -1.3)];
const T45_PHASES: [Option<TriggerPhase>; 4] = [
    None,
    Some(TriggerPhase::Enter),
    Some(TriggerPhase::Stay),
    Some(TriggerPhase::Exit),
];

/// Run four frames of a body of half 0.2 at `T45_FRAMES` through `step`
/// (one tracker call per frame) and return what each frame reported for
/// trigger 0.
fn trigger_frames(
    mut step: impl FnMut(&mut TriggerTracker<4>, &Aabb),
) -> [Option<TriggerPhase>; 4] {
    let mut t = TriggerTracker::<4>::new();
    let mut out = [None; 4];
    for (k, (x, z)) in T45_FRAMES.into_iter().enumerate() {
        t.begin_frame();
        step(
            &mut t,
            &Aabb::from_center_half(v(x, 1.0, z), v(0.2, 0.2, 0.2)),
        );
        let mut ev = [blank_event(); 4];
        let n = t.end_frame(&mut ev);
        assert!(n <= 1);
        out[k] = ev[..n].first().map(|e| e.phase);
    }
    out
}

fn t45() -> Solid {
    Solid::yawed(v(0.0, 1.0, 0.0), v(2.0, 1.0, 0.5), 45.0f32.to_radians(), 1)
}

#[test]
fn a_turned_trigger_fires_inside_its_footprint_only() {
    let zone = [t45()];
    assert!(close(zone[0].aabb.half().x, 1.768, 2e-3) && close(zone[0].aabb.half().z, 1.768, 2e-3));
    // `track`.
    assert_eq!(
        trigger_frames(|t, a| t.track(1, a, &zone, LAYER_ALL)),
        T45_PHASES
    );
    // Its bounds alone would have entered on the first frame.
    let plain = [bounds_of(&zone[0])];
    let frames = trigger_frames(|t, a| t.track(1, a, &plain, LAYER_ALL));
    assert_eq!(frames[0], Some(TriggerPhase::Enter));
    // `track_in`, a grid of one trigger.
    let (mut starts, mut refs) = (vec![], vec![]);
    let size = StaticWorld::size(&zone, 4.0).unwrap();
    starts.resize(size.starts, 0);
    refs.resize(size.refs, 0);
    let grid = StaticWorld::build(&zone, 4.0, &mut starts, &mut refs).unwrap();
    assert_eq!(
        trigger_frames(|t, a| t.track_in(1, a, &grid, LAYER_ALL)),
        T45_PHASES
    );
    // `CellWorld::track`: the trigger in cell 0, with a floor.
    let floor = [Solid::new(
        Aabb::new(v(-5.0, -1.0, -5.0), v(5.0, 0.0, 5.0)),
        1,
    )];
    let blank = CellPart {
        cell: 0,
        base: 0,
        grid: None,
        trigger_base: 0,
        triggers: &[],
    };
    let (mut u, mut parts) = (
        vec![0u16; grids_size(&floor, &[0], 0.0).unwrap()],
        vec![blank; part_count(&[0], &[0])],
    );
    let parts = build_parts(&floor, &[0], &zone, &[0], 0.0, &mut u, &mut parts).unwrap();
    let mut world = CellWorld::new(parts, &[], &[]).unwrap();
    world.set_loaded(1);
    assert_eq!(
        trigger_frames(|t, a| world.track(t, 1, a, LAYER_ALL)),
        T45_PHASES
    );
}

/// A ramp-kind solid used as a trigger zone is its box for `track`, as it
/// was before turned boxes: the wedge's empty corner still fires it, in the
/// scan and in a cell (ADR 0035 §18).
#[test]
fn a_ramp_kind_zone_is_its_box_for_tracking() {
    let b = Aabb::new(v(0.0, 0.0, -1.0), v(4.0, 2.0, 1.0));
    let zone = [Solid::ramp(b, 1, physics::RampDir::PosX)];
    // Above the slope at the low end or at the high end: one of the two
    // corners is outside the wedge, both are inside the box.
    let corners = [v(0.3, 1.8, 0.0), v(3.7, 1.8, 0.0)];
    let q = |c: Vec3| Aabb::from_center_half(c, v(0.1, 0.1, 0.1));
    let outside = corners
        .iter()
        .filter(|c| !zone[0].overlaps_aabb(&q(**c)))
        .count();
    assert_eq!(outside, 1, "the wedge leaves one corner empty");
    let blank = CellPart {
        cell: 0,
        base: 0,
        grid: None,
        trigger_base: 0,
        triggers: &[],
    };
    let (mut u, mut parts) = (vec![0u16; 8], vec![blank; part_count(&[], &[0])]);
    let parts = build_parts(&[], &[], &zone, &[0], 0.0, &mut u, &mut parts).unwrap();
    let mut world = CellWorld::new(parts, &[], &[]).unwrap();
    world.set_loaded(1);
    for c in corners {
        let mut scan = TriggerTracker::<4>::new();
        scan.begin_frame();
        scan.track(1, &q(c), &zone, LAYER_ALL);
        let mut cell = TriggerTracker::<4>::new();
        cell.begin_frame();
        world.track(&mut cell, 1, &q(c), LAYER_ALL);
        for t in [&mut scan, &mut cell] {
            let mut ev = [blank_event(); 4];
            assert_eq!(t.end_frame(&mut ev), 1, "{c:?}");
            assert_eq!(ev[0].phase, TriggerPhase::Enter);
        }
    }
}

#[test]
fn round_overlaps_follow_the_turn() {
    let s = b30();
    let ball = physics::CastShape::Sphere { radius: 0.3 };
    // Local (0.80, 1.62): far from the face.
    assert!(!s.overlaps_shape(ball, v(1.5, 1.0, 1.0)));
    // Local (-0.22, -0.82): 0.32 from the face, the ball is 0.3 wide.
    assert!(!s.overlaps_shape(ball, v(-0.6, 1.0, -0.6)));
    // Local (-0.20, -0.75): 0.25 from the face.
    assert!(s.overlaps_shape(ball, v(-0.55, 1.0, -0.55)));
    // The bounds' corner is empty for every round shape.
    let cap = physics::CastShape::Capsule {
        radius: 0.3,
        height: 1.2,
    };
    assert!(!s.overlaps_shape(cap, v(1.8, 1.0, 1.0)));
    assert!(bounds_of(&s).overlaps_shape(cap, v(1.8, 1.0, 1.0)));
    // A box overlap tests the two turned axes.
    let q = |c: Vec3| Aabb::from_center_half(c, v(0.2, 0.2, 0.2));
    assert!(!s.overlaps_aabb(&q(v(1.8, 1.0, 1.0))));
    assert!(s.overlaps_aabb(&q(v(0.5, 1.0, 0.5))));
}

// ---------------------------------------------------------------- casts ----

fn cast(shape: CastShape, s: &Solid, from: Vec3, to: Vec3) -> Option<physics::ShapeHit> {
    shape_cast_solids(shape, from, to, LAYER_ALL, core::slice::from_ref(s))
}

const CAPSULE: CastShape = CastShape::Capsule {
    radius: 0.3,
    height: 1.2,
};

#[test]
fn a_capsule_cast_hits_the_real_face() {
    let s = b30();
    let (from, to) = (v(-5.0, 1.0, 0.0), v(5.0, 1.0, 0.0));
    let h = cast(CAPSULE, &s, from, to).unwrap();
    assert!(close(h.t, 3.4, 2e-3), "t = {}", h.t);
    assert!(close(h.fraction, 0.34, 2e-4), "fraction = {}", h.fraction);
    assert!(near(h.normal, v(-0.5, 0.0, -0.866), 2e-3), "{:?}", h.normal);
    assert!(!h.inside && h.index == 0);
    // The solid as its bounds: 0.68 m sooner.
    let hb = cast(CAPSULE, &bounds_of(&s), from, to).unwrap();
    assert!(
        close(hb.t, 5.0 - s.aabb.half().x - 0.3, 2e-3),
        "t = {}",
        hb.t
    );
    // A sphere of the capsule's radius meets the same face at the same t.
    let ball = cast(CastShape::Sphere { radius: 0.3 }, &s, from, to).unwrap();
    assert!(close(ball.t, h.t, 1e-6) && ball.normal == h.normal);
}

#[test]
fn a_box_cast_hits_the_real_face() {
    let s = b30();
    let shape = CastShape::Box {
        half: v(0.3, 0.55, 0.3),
    };
    let (from, to) = (v(-5.0, 1.0, 0.0), v(5.0, 1.0, 0.0));
    let h = cast(shape, &s, from, to).unwrap();
    assert!(close(h.t, 3.1804, 2e-3), "t = {}", h.t);
    assert!(near(h.normal, v(-0.5, 0.0, -0.866), 2e-3), "{:?}", h.normal);
    assert!(!h.inside && close(h.fraction, h.t / 10.0, 1e-5));
    let hb = cast(shape, &bounds_of(&s), from, to).unwrap();
    assert!(
        close(hb.t, 5.0 - s.aabb.half().x - 0.3, 2e-3),
        "t = {}",
        hb.t
    );
    // Already overlapping: inside, at once, and the normal is the way out
    // `penetration` takes (the nearest face of the turned box).
    let i = cast(shape, &s, v(0.5, 1.0, 0.5), v(5.0, 1.0, 0.5)).unwrap();
    let (way_out, _) = s.penetration(shape, v(0.5, 1.0, 0.5)).unwrap();
    assert!(i.inside && i.t == 0.0 && i.normal == way_out && way_out != Vec3::ZERO);
    // No motion and no overlap: nothing.
    assert!(cast(shape, &s, from, from).is_none());
}

#[test]
fn casts_pass_the_empty_corners() {
    let s = b30();
    // Down through the corner column the bounds fill and the box does not.
    let ball = CastShape::Sphere { radius: 0.2 };
    let (from, to) = (v(1.8, 5.0, 1.0), v(1.8, -3.0, 1.0));
    assert!(cast(ball, &s, from, to).is_none());
    assert!(cast(ball, &bounds_of(&s), from, to).is_some());
    let sq = CastShape::Box {
        half: v(0.2, 0.2, 0.2),
    };
    assert!(cast(sq, &s, from, to).is_none());
    assert!(cast(sq, &bounds_of(&s), from, to).is_some());
    // A capsule dropped on the top lands on it: 5 − 2 − 0.6.
    let h = cast(CAPSULE, &s, v(0.0, 5.0, 0.0), v(0.0, -3.0, 0.0)).unwrap();
    assert!(
        close(h.t, 2.4, 1e-4) && near(h.normal, v(0.0, 1.0, 0.0), 1e-4),
        "{h:?}"
    );
}

/// `shape` grown a little (the contact must overlap it).
fn grown(shape: CastShape, e: f32) -> CastShape {
    match shape {
        CastShape::Sphere { radius } => CastShape::Sphere { radius: radius + e },
        CastShape::Capsule { radius, height } => CastShape::Capsule {
            radius: radius + e,
            height: height + 2.0 * e,
        },
        CastShape::Box { half } => CastShape::Box {
            half: half + Vec3::ONE * e,
        },
    }
}

fn shapes() -> [CastShape; 4] {
    [
        CastShape::Sphere { radius: 0.35 },
        CastShape::Capsule {
            radius: 0.3,
            height: 1.6,
        },
        CastShape::Box {
            half: v(0.3, 0.55, 0.3),
        },
        CastShape::Sphere { radius: 1.3 },
    ]
}

/// The contact is the real first contact, found by sampling the path with
/// the overlap predicate (a different route from the casts' sweep): nothing
/// before it overlaps, a slightly larger shape overlaps at it, and a miss
/// never overlaps.
#[test]
fn yawed_casts_equal_sampling() {
    let mut r = Rng(0x5EED_CA57);
    let (mut hit, mut missed, mut inside) = (0, 0, 0);
    for k in 0..300 {
        let half = v(r.range(0.5, 2.5), r.range(0.3, 1.5), r.range(0.3, 1.5));
        let deg = (k % 4) as f32 * 90.0 + r.range(4.0, 86.0);
        let c = v(r.range(-2.0, 2.0), r.range(0.0, 2.0), r.range(-2.0, 2.0));
        let s = Solid::yawed(c, half, deg.to_radians(), 1);
        assert!(s.is_yawed());
        let from = v(r.range(-8.0, 8.0), r.range(-1.0, 5.0), r.range(-8.0, 8.0));
        let to = v(r.range(-8.0, 8.0), r.range(-1.0, 5.0), r.range(-8.0, 8.0));
        let d = to - from;
        let len = d.dot(d).sqrt();
        let at = |t: f32| from + d * (t / len);
        for shape in shapes() {
            let h = cast(shape, &s, from, to);
            if let Some(h) = h.filter(|h| h.inside) {
                assert!(s.overlaps_shape(shape, from) && h.t == 0.0, "{shape:?}");
                inside += 1;
                continue;
            }
            assert!(!s.overlaps_shape(shape, from), "{shape:?} starts inside");
            let end = h.map_or(len, |h| h.t);
            for i in 0..=2000 {
                let t = len * i as f32 / 2000.0;
                if t < end - 2e-3 {
                    assert!(
                        !s.overlaps_shape(shape, at(t)),
                        "{shape:?} {k}: {t} < {end}"
                    );
                }
            }
            match h {
                Some(h) => {
                    assert!(
                        s.overlaps_shape(grown(shape, 2e-3), at(h.t)),
                        "{shape:?} {k}"
                    );
                    let nn = h.normal.dot(h.normal);
                    assert!((nn - 1.0).abs() < 1e-3, "{shape:?}: |n|² = {nn}");
                    hit += 1;
                }
                None => missed += 1,
            }
        }
    }
    assert!(
        hit > 150 && missed > 150 && inside > 5,
        "{hit} {missed} {inside}"
    );
}

#[test]
fn yawed_one_way_boxes_stop_casts_from_above_only() {
    let mut deck = Solid::yawed(v(0.0, 1.1, 0.0), v(2.0, 0.1, 2.0), 20.0f32.to_radians(), 1);
    deck.kind = physics::SurfaceKind::OneWay;
    let ball = CastShape::Sphere { radius: 0.25 };
    let go = |shape, from, to| cast(shape, &deck, from, to);
    // Falling onto it: lands on the top.
    let down = go(ball, v(0.0, 3.0, 0.0), v(0.0, 0.0, 0.0)).expect("lands");
    assert!(close(down.t, 3.0 - 1.2 - 0.25, 1e-4) && near(down.normal, v(0.0, 1.0, 0.0), 1e-4));
    // Jumping up through it, and walking through its side from below.
    assert!(go(ball, v(0.0, 0.0, 0.0), v(0.0, 3.0, 0.0)).is_none());
    assert!(go(ball, v(-4.0, 1.1, 0.0), v(4.0, 1.1, 0.0)).is_none());
    // A box resting on it, cast down: touching at once (not inside).
    let feet = CastShape::Box {
        half: v(0.3, 0.5, 0.3),
    };
    let rest = go(feet, v(0.0, 1.7, 0.0), v(0.0, 1.0, 0.0)).unwrap();
    assert!(!rest.inside && rest.t == 0.0);
}

/// `Collider::path` names the path every collider takes, matching what
/// `world_solid` and `world_trigger` build.
#[test]
fn a_collider_names_its_path() {
    use trino_core::physics::{BoundsReason as Why, ColliderPath as P, RampDir};
    let one = v(1.0, 1.0, 1.0);
    let boxc = Collider::solid_box(v(1.0, 0.5, 2.0));
    let turned = yaw_matrix(0.52, one, Vec3::ZERO);
    let tilt = Mat34::from_rotation_scale_translation(v(0.29, 0.0, 0.0), one, Vec3::ZERO);
    // A parent scaled (3, 1, 1) above a turned child shears it.
    let shear = Mat34::from_rotation_scale_translation(Vec3::ZERO, v(3.0, 1.0, 1.0), Vec3::ZERO)
        .mul(&yaw_matrix(0.5, one, Vec3::ZERO));
    assert_eq!(boxc.path(&Mat34::IDENTITY), P::Box);
    assert_eq!(
        boxc.path(&yaw_matrix(core::f32::consts::FRAC_PI_2, one, Vec3::ZERO)),
        P::Box,
        "a quarter turn is aligned"
    );
    assert!(matches!(boxc.path(&turned), P::Yawed(y) if close(y.radians(), 0.52, 8e-3)));
    assert_eq!(boxc.path(&tilt), P::Bounds(Why::Tilted));
    let oneway = Collider {
        one_way: true,
        ..boxc
    };
    assert_eq!(oneway.path(&Mat34::IDENTITY), P::OneWay);
    assert!(matches!(oneway.path(&turned), P::Yawed(_)));
    let trig = Collider {
        trigger: true,
        ..boxc
    };
    assert_eq!(trig.path(&Mat34::IDENTITY), P::Trigger);
    assert!(matches!(trig.path(&turned), P::Yawed(_)));
    assert_eq!(trig.path(&tilt), P::Bounds(Why::Tilted));
    let ramp = Collider {
        shape: Shape::Ramp {
            half: v(1.0, 0.5, 2.0),
            dir: RampDir::PosZ,
        },
        ..boxc
    };
    assert_eq!(ramp.path(&Mat34::IDENTITY), P::Wedge);
    assert_eq!(ramp.path(&turned), P::Bounds(Why::RampOffAxis));
    assert_eq!(ramp.path(&tilt), P::Bounds(Why::Tilted));
    let sphere = Collider {
        shape: Shape::Sphere { radius: 1.0 },
        ..boxc
    };
    assert_eq!(sphere.path(&turned), P::Bounds(Why::Round));
    assert_eq!(boxc.path(&shear), P::Bounds(Why::Sheared));
    // And the path agrees with what the world holds.
    for m in [Mat34::IDENTITY, turned, tilt] {
        let yawed = matches!(boxc.path(&m), P::Yawed(_));
        assert_eq!(boxc.world_solid(&m).unwrap().is_yawed(), yawed);
    }
}

// ---- casts that start in exact contact (ADR 0035 §18: the open interior) ----

/// The shapes of the contact tests, each with the centre height at which it
/// rests exactly on a face at y = 1.
fn resting_shapes() -> [(CastShape, f32); 3] {
    [
        (
            CastShape::Box {
                half: v(0.3, 0.5, 0.3),
            },
            1.5,
        ),
        (CastShape::Sphere { radius: 0.5 }, 1.5),
        (
            CastShape::Capsule {
                radius: 0.3,
                height: 1.2,
            },
            1.6,
        ),
    ]
}

/// A crate 4 × 1 × 1 m on the floor turned by `yaw` (0 is the aligned path,
/// 0.01 rad a tiny turn on the turned path, 30° a real one).
fn crate_at(yaw: f32) -> Solid {
    Solid::yawed(v(0.0, 0.5, 0.0), v(2.0, 0.5, 0.5), yaw, 1)
}

const CONTACT_YAWS: [f32; 3] = [0.0, 0.01, core::f32::consts::FRAC_PI_6];

/// A shape resting exactly on a crate is free to slide along its top or to
/// leave it, at yaw 0, a tiny yaw and 30° alike: its interior never meets
/// the crate's. Moving into the top is a hit at t = 0 with the top normal.
#[test]
fn a_cast_from_exact_contact_slides_and_leaves_at_every_yaw() {
    for yaw in CONTACT_YAWS {
        let s = crate_at(yaw);
        assert_eq!(s.is_yawed(), yaw != 0.0);
        for (shape, y) in resting_shapes() {
            let at = |x: f32, dy: f32, z: f32| v(x, y + dy, z);
            let free = |to: Vec3, what: &str| {
                let hit = shape_cast_solids(shape, at(-0.5, 0.0, 0.0), to, LAYER_ALL, &[s]);
                assert!(hit.is_none(), "yaw {yaw} {shape:?} {what}: {hit:?}");
            };
            free(at(0.5, 0.0, 0.0), "slides along the top");
            free(at(0.0, 0.0, 0.7), "slides sideways");
            free(at(0.5, 1.0, 0.0), "leaves diagonally up");
            free(at(-0.5, 1.0, 0.0), "leaves straight up");
            // Into the top: blocked where it stands, with the top's normal.
            let hit = shape_cast_solids(
                shape,
                at(-0.5, 0.0, 0.0),
                at(-0.5, -1.0, 0.0),
                LAYER_ALL,
                &[s],
            )
            .unwrap_or_else(|| panic!("yaw {yaw} {shape:?}: moving into the top is free"));
            assert!(
                hit.t < 1e-5 && !hit.inside && near(hit.normal, v(0.0, 1.0, 0.0), 1e-4),
                "yaw {yaw} {shape:?}: {hit:?}"
            );
        }
    }
}

/// The grid answers the same as the scan for casts from contact.
#[test]
fn casts_from_contact_are_the_same_in_the_grid() {
    for yaw in CONTACT_YAWS {
        let solids = [crate_at(yaw)];
        let (mut starts, mut refs) = ([0u16; 32], [0u16; 32]);
        let grid = StaticWorld::build(&solids, 4.0, &mut starts, &mut refs).unwrap();
        for (shape, y) in resting_shapes() {
            for to in [v(0.5, y, 0.0), v(0.5, y + 1.0, 0.0), v(-0.5, y - 1.0, 0.0)] {
                let from = v(-0.5, y, 0.0);
                assert_eq!(
                    grid.shape_cast(shape, from, to, LAYER_ALL),
                    shape_cast_solids(shape, from, to, LAYER_ALL, &solids)
                );
            }
        }
    }
}

/// Plan item A2's input: a box resting exactly on a crate turned 30° and
/// jumping off diagonally was blocked at t = 0 by a side face it did not
/// touch. It is free.
#[test]
fn a_box_jumping_off_a_turned_crate_is_not_blocked_by_a_side_face() {
    let s = Solid::yawed(v(0.0, 0.5, 0.0), v(2.0, 0.5, 0.5), 30f32.to_radians(), 1);
    let shape = CastShape::Box {
        half: v(0.3, 0.5, 0.3),
    };
    assert!(
        shape_cast_solids(shape, v(0.0, 1.5, 0.0), v(1.0, 2.5, 0.0), LAYER_ALL, &[s]).is_none()
    );
}

/// A cast that starts touching a wall and moves along it still meets the
/// next face ahead: grazing is free, arriving is a hit.
#[test]
fn sliding_along_a_face_still_hits_what_is_ahead() {
    for yaw in CONTACT_YAWS {
        let wall = crate_at(yaw);
        // A second crate 3 m along +X, its top level with the first.
        let ahead = Solid::yawed(v(4.0, 0.5, 0.0), v(0.5, 0.5, 2.0), 0.0, 1);
        for (shape, y) in resting_shapes() {
            // Resting on the top, sliding +X over the first crate and into the
            // second's side below... which is at the same top height: free.
            let free = shape_cast_solids(
                shape,
                v(-0.5, y, 0.0),
                v(6.0, y, 0.0),
                LAYER_ALL,
                &[wall, ahead],
            );
            assert!(free.is_none(), "yaw {yaw} {shape:?}: {free:?}");
            // Lower by 0.3: the shape's underside is inside the crates' height.
            let low = shape_cast_solids(
                shape,
                v(-5.0, y - 0.3, 0.0),
                v(6.0, y - 0.3, 0.0),
                LAYER_ALL,
                &[wall, ahead],
            );
            assert!(
                low.is_some(),
                "yaw {yaw} {shape:?}: a body below the top meets the crate"
            );
        }
    }
}

// ---- continuity across YAW_EPS (ADR 0035 §16) ----

/// `Solid::new(box)` turned by `deg` degrees with the exact direction (the
/// tests' `f32::sin`, not the core's), so the turn is the only difference.
fn turned_by(c: Vec3, h: Vec3, deg: f32) -> Solid {
    let a = deg.to_radians();
    Solid::new(Aabb::from_center_half(c, h), 1).with_yaw(Yaw::new(a.cos(), -a.sin(), h.x, h.z))
}

/// A turn under `YAW_EPS` (sin 0.005° = 8.7e-5) is the aligned box, one over
/// it (0.01°, sin = 1.7e-4) takes the turned path, and the two answer alike
/// to what the box moved: 0.01° is 1.7e-4 of a half length, 8.7e-4 m at the
/// tip of a 5 m one. No query jumps when the turn crosses the threshold.
#[test]
fn queries_are_continuous_across_the_yaw_threshold() {
    let (c, h) = (v(0.5, 1.0, -0.5), v(5.0, 1.0, 1.5));
    let aligned = Solid::new(Aabb::from_center_half(c, h), 1);
    assert!(!turned_by(c, h, 0.005).is_yawed(), "under the threshold");
    assert_eq!(turned_by(c, h, 0.005).aabb, aligned.aabb);
    let turned = turned_by(c, h, 0.01);
    assert!(turned.is_yawed(), "over the threshold");
    let mut r = Rng(0xC0DE_0181);
    // A face turned 0.01° moves by at most (lateral reach <= 6.5 m) * 1.75e-4
    // = 1.1e-3 m, and a ray meeting it at an angle moves its `t` by that
    // over the cosine of the angle (grazing rays are the loose ones).
    let tol_t = |dir: Vec3, normal: Vec3| 1.2e-3 / dir.dot(normal).abs().max(0.05);
    const TOL: f32 = 2e-3;
    let (mut rays, mut overlaps, mut casts, mut pushes) = (0, 0, 0, 0);
    for k in 0..3000 {
        // A ray from 12 m out at a point well inside the box: both hit.
        let target = c + v(
            r.range(-0.8, 0.8) * h.x,
            r.range(-0.8, 0.8) * h.y,
            r.range(-0.8, 0.8) * h.z,
        );
        let (a, b) = (r.range(0.0, core::f32::consts::TAU), r.range(-0.6, 0.6));
        let from = c + v(
            12.0 * b.cos() * a.cos(),
            12.0 * b.sin(),
            12.0 * b.cos() * a.sin(),
        );
        let d = target - from;
        let dir = d * (1.0 / d.dot(d).sqrt());
        let (ra, rt) = (
            raycast_solids(from, dir, 40.0, LAYER_ALL, &[aligned]),
            raycast_solids(from, dir, 40.0, LAYER_ALL, &[turned]),
        );
        let (ra, rt) = (
            ra.unwrap_or_else(|| panic!("{k}: aligned misses")),
            rt.unwrap(),
        );
        assert!(
            close(ra.t, rt.t, tol_t(dir, ra.normal)),
            "{k}: ray t {} vs {}",
            ra.t,
            rt.t
        );
        // The entry face is the same face unless the ray enters near an edge.
        if ra.normal.dot(rt.normal) < 0.99 {
            let p = from + dir * ra.t - c;
            let edge = [(p.x.abs() - h.x), (p.y.abs() - h.y), (p.z.abs() - h.z)];
            let near_edge = edge.iter().filter(|e| e.abs() < 5e-3).count() >= 2;
            assert!(near_edge, "{k}: normals {:?} vs {:?}", ra.normal, rt.normal);
        }
        rays += 1;

        // A small box well in or well out of the solid.
        let q = c + v(
            r.range(-1.0, 1.0) * (h.x + 1.0),
            r.range(-1.0, 1.0) * (h.y + 1.0),
            r.range(-1.0, 1.0) * (h.z + 1.0),
        );
        let small = CastShape::Box {
            half: v(0.1, 0.1, 0.1),
        };
        let sd = ((q.x - c.x).abs() - (h.x + 0.1))
            .max((q.y - c.y).abs() - (h.y + 0.1))
            .max((q.z - c.z).abs() - (h.z + 0.1));
        if sd.abs() > 0.01 {
            assert_eq!(
                aligned.overlaps_shape(small, q),
                turned.overlaps_shape(small, q),
                "{k}: overlap at {q:?} (sd {sd})"
            );
            overlaps += 1;
        }

        // A box cast at the centre from outside: the same stop.
        let big = CastShape::Box {
            half: v(0.3, 0.4, 0.3),
        };
        let d_cast = target - from;
        let (ha, ht) = (
            shape_cast_solids(big, from, target, LAYER_ALL, &[aligned]),
            shape_cast_solids(big, from, target, LAYER_ALL, &[turned]),
        );
        let (ha, ht) = (ha.unwrap(), ht.unwrap());
        let dir = d_cast * (1.0 / d_cast.dot(d_cast).sqrt());
        assert!(
            close(ha.t, ht.t, tol_t(dir, ha.normal)),
            "{k}: cast t {} vs {}",
            ha.t,
            ht.t
        );
        casts += 1;

        // A sphere sunk into one face, clear of ties: the same push.
        let ball = CastShape::Sphere { radius: 0.3 };
        let d = q - c;
        let exits = [
            h.x - d.x.abs() + 0.3,
            h.y - d.y.abs() + 0.3,
            h.z - d.z.abs() + 0.3,
        ];
        let mut sorted = exits;
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let inside = d.x.abs() < h.x - 0.01 && d.y.abs() < h.y - 0.01 && d.z.abs() < h.z - 0.01;
        if inside && sorted[1] - sorted[0] > 0.02 {
            let (pa, pt) = (aligned.penetration(ball, q), turned.penetration(ball, q));
            let ((na, da), (nt, dt)) = (pa.unwrap(), pt.unwrap());
            assert!(close(da, dt, TOL), "{k}: depth {da} vs {dt}");
            assert!(na.dot(nt) > 0.999, "{k}: push {na:?} vs {nt:?}");
            pushes += 1;
        }
    }
    assert!(
        rays == 3000 && overlaps > 1500 && casts == 3000 && pushes > 100,
        "{rays} {overlaps} {casts} {pushes}"
    );
}
