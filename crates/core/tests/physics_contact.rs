//! Physics 2.2 (issue #181, ADR 0035 §18): the contact rule of a cast on
//! every path. A shape that starts exactly on a surface is free to slide
//! along it and to leave it, and blocked at `t = 0` (with the surface's
//! normal) when it moves into it: on aligned boxes, turned boxes, ramps and
//! mesh triangles alike, for spheres, capsules and boxes. The character
//! mover that rests on `shape_cast` + `penetration` relies on all of it
//! (a body that cannot jump, sticks to a wall or falls through a floor is a
//! wrong contact rule here).

use trino_core::physics::{
    CastShape, MeshCollider, MeshInstance, RampDir, ShapeHit, shape_cast_solids,
};
use trino_core::{Aabb, LAYER_ALL, Mat34, Solid, StaticWorld, Vec3, World};

mod common;
use common::meshes::tcol;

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

const BOX: CastShape = CastShape::Box {
    half: Vec3::new(0.25, 0.5, 0.25),
};
const BALL: CastShape = CastShape::Sphere { radius: 0.5 };
const CAPSULE: CastShape = CastShape::Capsule {
    radius: 0.3,
    height: 1.2,
};
const SHAPES: [CastShape; 3] = [BOX, BALL, CAPSULE];

/// How far the shape's lowest point is below its centre.
fn foot(shape: CastShape) -> f32 {
    match shape {
        CastShape::Box { half } => half.y,
        CastShape::Sphere { radius } => radius,
        CastShape::Capsule { height, .. } => height * 0.5,
    }
}

/// A surface the tests rest shapes on: the casts, the overlap test (which
/// defines "touching"), the unit normal of the supporting plane and where
/// a shape of `shape` rests above `(x, z)` (a guess within 0.4 m; the test
/// finds the exact height).
struct Scene<'a> {
    name: &'static str,
    cast: Box<dyn Fn(CastShape, Vec3, Vec3) -> Option<ShapeHit> + 'a>,
    overlaps: Box<dyn Fn(CastShape, Vec3) -> bool + 'a>,
    /// Unit, out of the surface.
    n: Vec3,
    /// Two unit directions along the plane.
    along: [Vec3; 2],
    guess: Box<dyn Fn(CastShape, f32, f32) -> f32 + 'a>,
    /// The `(x, z)` the shape rests at.
    at: (f32, f32),
    /// Is `guess` exact (a flat surface at a round height), or must the
    /// test find the touching height by the engine's own overlap test (a
    /// slope, whose normal the core's approximate `sqrt` rounds)?
    exact: bool,
}

/// The lowest centre height at which `shape` does not overlap the scene:
/// touching, as the engine itself judges it (bisected on the float's bits).
fn rest(sc: &Scene, shape: CastShape) -> Vec3 {
    let (x, z) = sc.at;
    let g = (sc.guess)(shape, x, z);
    if sc.exact {
        return v(x, g, z);
    }
    let (mut lo, mut hi) = (g - 0.4, g + 0.4);
    assert!(
        (sc.overlaps)(shape, v(x, lo, z)) && !(sc.overlaps)(shape, v(x, hi, z)),
        "{} {shape:?}: the search window around {g} is wrong",
        sc.name
    );
    // Both positive: the bits are ordered like the values.
    let (mut a, mut b) = (lo.to_bits(), hi.to_bits());
    while b - a > 1 {
        let m = a + (b - a) / 2;
        if (sc.overlaps)(shape, v(x, f32::from_bits(m), z)) {
            a = m;
        } else {
            b = m;
        }
    }
    lo = f32::from_bits(a);
    hi = f32::from_bits(b);
    let _ = lo;
    v(x, hi, z)
}

/// A one-triangle floor at y = 0 (a big triangle).
fn tri_floor_blob() -> Vec<u8> {
    let verts = [
        v(-10.0, 0.0, -10.0),
        v(-10.0, 0.0, 10.0),
        v(10.0, 0.0, -10.0),
    ];
    tcol(&verts, &[[0, 1, 2]])
}

/// A two-triangle floor at y = 0: the shared edge runs from (-5, 0, 5) to
/// (5, 0, -5), through the origin.
fn quad_floor_blob() -> Vec<u8> {
    let verts = [
        v(-5.0, 0.0, -5.0),
        v(-5.0, 0.0, 5.0),
        v(5.0, 0.0, -5.0),
        v(5.0, 0.0, 5.0),
    ];
    tcol(&verts, &[[0, 1, 2], [2, 1, 3]])
}

fn mesh_scene<'a>(name: &'static str, inst: &'a MeshInstance<'a>, at: (f32, f32)) -> Scene<'a> {
    Scene {
        name,
        cast: Box::new(move |s, a, b| inst.shape_cast(s, a, b)),
        overlaps: Box::new(move |s, c| {
            let mut out = [0u32; 1];
            inst.overlap_shape(s, c, &mut out) > 0
        }),
        n: v(0.0, 1.0, 0.0),
        along: [v(1.0, 0.0, 0.0), v(0.0, 0.0, 1.0)],
        guess: Box::new(|s, _, _| foot(s)),
        at,
        exact: true,
    }
}

/// A ramp rising 1 m over 2 m toward +X (its slope's normal is
/// `(-1, 2, 0) / sqrt 5`).
fn ramp() -> Solid {
    Solid::ramp(
        Aabb::new(v(-1.0, 0.0, -2.0), v(1.0, 1.0, 2.0)),
        1,
        RampDir::PosX,
    )
}

const SLOPE: f32 = 0.5;

fn ramp_scene<'a>(
    name: &'static str,
    solids: &'a [Solid; 1],
    n: Vec3,
    along: [Vec3; 2],
    at: (f32, f32),
    exact: bool,
    guess: impl Fn(CastShape, f32, f32) -> f32 + 'a,
) -> Scene<'a> {
    Scene {
        name,
        cast: Box::new(move |s, a, b| shape_cast_solids(s, a, b, LAYER_ALL, solids)),
        overlaps: Box::new(move |s, c| solids[0].overlaps_shape(s, c)),
        n,
        along,
        guess: Box::new(guess),
        at,
        exact,
    }
}

fn unit(x: Vec3) -> Vec3 {
    x * (1.0 / x.dot(x).sqrt())
}

/// What a shape's centre height is when it rests on the ramp's slope at
/// centre `x`: the box by its +X bottom edge, the round shapes by their
/// lowest sphere against the plane.
fn on_slope(shape: CastShape, x: f32, _z: f32) -> f32 {
    let slope_y = |x: f32| (x + 1.0) * SLOPE;
    match shape {
        CastShape::Box { half } => slope_y(x + half.x) + half.y,
        CastShape::Sphere { radius } => slope_y(x) + radius * 1.118_034,
        CastShape::Capsule { radius, height } => {
            slope_y(x) + radius * 1.118_034 + (height * 0.5 - radius)
        }
    }
}

/// Every scene of the contact tests, built from the fixtures.
fn with_scenes(f: impl Fn(&Scene)) {
    let (tb, qb) = (tri_floor_blob(), quad_floor_blob());
    let tri = MeshInstance::new(MeshCollider::parse(&tb).unwrap(), Mat34::IDENTITY);
    let quad = MeshInstance::new(MeshCollider::parse(&qb).unwrap(), Mat34::IDENTITY);
    let ramp = [ramp()];
    let slope_n = unit(v(-1.0, 2.0, 0.0));
    let slope_t = unit(v(2.0, 1.0, 0.0));
    f(&mesh_scene("one-triangle floor", &tri, (-4.0, -3.0)));
    // On the shared edge, and the cast runs across and along it.
    f(&mesh_scene(
        "two-triangle floor, on the edge",
        &quad,
        (0.0, 0.0),
    ));
    f(&ramp_scene(
        "ramp slope",
        &ramp,
        slope_n,
        [slope_t, v(0.0, 0.0, 1.0)],
        (0.25, 0.0),
        false,
        on_slope,
    ));
    // The top edge, at x = 1, y = 1: a shape directly above it.
    f(&ramp_scene(
        "ramp top edge",
        &ramp,
        v(0.0, 1.0, 0.0),
        [v(1.0, 0.0, 0.0), v(0.0, 0.0, 1.0)],
        (1.0, 0.0),
        true,
        |s, _, _| 1.0 + foot(s),
    ));
}

/// Free: it moves along or away from the surface. Blocked: it moves into
/// it. Every direction has length 1.
fn free_dirs(sc: &Scene) -> Vec<(&'static str, Vec3)> {
    let (n, [a, b]) = (sc.n, sc.along);
    vec![
        ("straight up", n),
        ("diagonally up (along a)", n + a),
        ("diagonally up (along -a)", n - a),
        ("diagonally up (along b)", n + b),
        ("along a", a),
        ("along -a", -a),
        ("along b", b),
        ("along -b", -b),
        ("along a+b", unit(a + b)),
    ]
}

fn into_dirs(sc: &Scene) -> Vec<(&'static str, Vec3)> {
    let (n, [a, _]) = (sc.n, sc.along);
    vec![
        ("straight into it", -n),
        ("into it and along", -n + a * 0.5),
        ("down", v(0.0, -1.0, 0.0)),
    ]
}

fn dir_len(d: Vec3, len: f32) -> Vec3 {
    unit(d) * len
}

/// A shape exactly on a surface slides along it and leaves it: no hit, on
/// every path (aligned box ramp, mesh triangle, the shared edge of two
/// triangles, a ramp's slope and its top edge).
#[test]
fn a_shape_resting_on_a_surface_slides_and_leaves_on_every_path() {
    let bad = std::cell::RefCell::new(Vec::new());
    with_scenes(|sc| {
        for shape in SHAPES {
            let from = rest(sc, shape);
            for (what, d) in free_dirs(sc) {
                let hit = (sc.cast)(shape, from, from + dir_len(d, 1.0));
                if let Some(h) = hit {
                    bad.borrow_mut().push(format!(
                        "{} {shape:?} {what}: t {} n {:?} inside {}",
                        sc.name, h.t, h.normal, h.inside
                    ));
                }
            }
        }
    });
    let bad = bad.into_inner();
    assert!(bad.is_empty(), "{} blocked:\n{}", bad.len(), bad.join("\n"));
}

/// Direction noise below the parallel tolerance is parallel, on every path: a
/// shape resting on a surface that slides or leaves with up to 9e-7 of
/// drift into it (what rounding leaves of a direction projected on the plane)
/// is not blocked.
#[test]
fn a_hair_of_drift_into_the_surface_does_not_block_a_resting_shape() {
    let r = std::cell::RefCell::new(Rng(0x0bad_cafe));
    let bad = std::cell::RefCell::new(Vec::new());
    with_scenes(|sc| {
        for shape in SHAPES {
            let from = rest(sc, shape);
            for (what, d) in free_dirs(sc) {
                for _ in 0..20 {
                    let drift = -sc.n * r.borrow_mut().range(0.0, 9e-7);
                    let to = from + dir_len(d, 1.0) + drift;
                    if let Some(h) = (sc.cast)(shape, from, to) {
                        bad.borrow_mut().push(format!(
                            "{} {shape:?} {what} + {drift:?}: t {} n {:?}",
                            sc.name, h.t, h.normal
                        ));
                    }
                }
            }
        }
    });
    let bad = bad.into_inner();
    assert!(
        bad.is_empty(),
        "{} blocked:\n{}",
        bad.len(),
        bad[..bad.len().min(10)].join("\n")
    );
}

/// Moving into the surface from exact contact is a hit at `t = 0` with the
/// surface's normal (never negative zero).
#[test]
fn moving_into_a_surface_from_contact_is_a_hit_at_zero() {
    let bad = std::cell::RefCell::new(Vec::new());
    with_scenes(|sc| {
        for shape in SHAPES {
            let from = rest(sc, shape);
            for (what, d) in into_dirs(sc) {
                let hit = (sc.cast)(shape, from, from + dir_len(d, 1.0));
                match hit {
                    Some(h)
                        if h.t < 1e-4
                            && !h.inside
                            && h.normal.dot(sc.n) > 0.9
                            && h.t.to_bits() != 0x8000_0000
                            && h.fraction.to_bits() != 0x8000_0000 => {}
                    other => bad
                        .borrow_mut()
                        .push(format!("{} {shape:?} {what}: {other:?}", sc.name)),
                }
            }
        }
    });
    let bad = bad.into_inner();
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}

/// `t` is never negative zero: landing on a top face from above, on the
/// aligned path, the turned path, a ramp's wall and a mesh.
#[test]
fn a_hit_at_zero_is_positive_zero() {
    let crate_at = |yaw: f32| Solid::yawed(v(0.0, 0.5, 0.0), v(2.0, 0.5, 0.5), yaw, 1);
    for yaw in [0.0, 0.01, 0.5] {
        let s = crate_at(yaw);
        for shape in SHAPES {
            let y = 1.0 + foot(shape);
            let hit = shape_cast_solids(
                shape,
                v(-0.5, y, 0.0),
                v(-0.5, y - 1.0, 0.0),
                LAYER_ALL,
                &[s],
            )
            .unwrap();
            assert!(
                hit.t < 1e-5 && hit.t.to_bits() != 0x8000_0000,
                "yaw {yaw} {shape:?}: t bits {:#x}",
                hit.t.to_bits()
            );
            assert!(
                hit.fraction.to_bits() != 0x8000_0000,
                "yaw {yaw} {shape:?}: fraction bits {:#x}",
                hit.fraction.to_bits()
            );
        }
    }
}

// ---- one parallel tolerance ----

/// A direction component in `[1e-9, 1e-6)` is parallel on every path: a
/// box resting on a top face moving along it with a hair of a downward
/// drift is free whether the crate is aligned, turned 0.01 rad or a mesh
/// floor, and blocked on all three once the drift is clearly into it.
#[test]
fn the_parallel_tolerance_is_one_value_on_every_path() {
    let floor = tri_floor_blob();
    let mesh = MeshInstance::new(MeshCollider::parse(&floor).unwrap(), Mat34::IDENTITY);
    let crates = [
        Solid::yawed(v(0.0, -0.5, 0.0), v(4.0, 0.5, 4.0), 0.0, 1),
        Solid::yawed(v(0.0, -0.5, 0.0), v(4.0, 0.5, 4.0), 0.01, 1),
    ];
    assert!(!crates[0].is_yawed() && crates[1].is_yawed());
    let shape = BOX;
    let from = v(-1.0, 0.5, 0.0);
    let mut bad = Vec::new();
    for d in [
        1e-10f32, 1e-9, 3e-9, 1e-8, 1e-7, 5e-7, 9e-7, 2e-6, 1e-5, 1e-4,
    ] {
        let to = from + v(1.0, -d, 0.0);
        let results = [
            (
                "aligned",
                shape_cast_solids(shape, from, to, LAYER_ALL, &crates[..1]),
            ),
            (
                "turned",
                shape_cast_solids(shape, from, to, LAYER_ALL, &crates[1..]),
            ),
            ("mesh", mesh.shape_cast(shape, from, to)),
        ];
        let free: Vec<bool> = results.iter().map(|r| r.1.is_none()).collect();
        if free.iter().any(|f| *f != free[0]) {
            bad.push(format!("drift {d:e}: {results:?}"));
        }
        // Clearly into the face: all three block; hair-sized: all three free.
        if d >= 2e-6 && free[0] {
            bad.push(format!("drift {d:e} should block: {results:?}"));
        }
        if d <= 9e-7 && !free[0] {
            bad.push(format!("drift {d:e} should be free: {results:?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ---- a tangent graze is not a contact (round shapes, edges and vertices) ----

/// A flat floor of `n × n` one-metre quads at y = 0 centred on the origin,
/// each split along its own diagonal: internal edges in both directions
/// and diagonals, and vertices where six triangles meet.
fn grid_floor_blob(n: usize) -> Vec<u8> {
    let half = n as f32 * 0.5;
    let mut verts = Vec::new();
    for z in 0..=n {
        for x in 0..=n {
            verts.push(v(x as f32 - half, 0.0, z as f32 - half));
        }
    }
    let w = (n + 1) as u16;
    let mut tris = Vec::new();
    for z in 0..n as u16 {
        for x in 0..n as u16 {
            let i = z * w + x;
            tris.push([i, i + w, i + 1]);
            tris.push([i + 1, i + w, i + w + 1]);
        }
    }
    tcol(&verts, &tris)
}

/// Resting exactly on a flat mesh floor, sliding in any direction across its
/// internal edges and vertices touches nothing: not for a sphere, a capsule
/// or a box. The sphere's edge and vertex tests used to take a tangent
/// graze (`disc == 0`) for a hit.
#[test]
fn a_shape_sliding_on_a_mesh_floor_does_not_catch_on_its_internal_edges() {
    let blob = grid_floor_blob(8);
    let inst = MeshInstance::new(MeshCollider::parse(&blob).unwrap(), Mat34::IDENTITY);
    let mut r = Rng(0x2468_ace1);
    let mut bad = Vec::new();
    let mut casts = 0;
    for k in 0..3000 {
        // Half the starts on a vertex or an edge, the rest anywhere.
        let (x, z) = match k % 3 {
            0 => ((r.range(-3.0, 3.0)).round(), (r.range(-3.0, 3.0)).round()),
            1 => (
                (r.range(-3.0, 3.0)).round() + 0.5,
                (r.range(-3.0, 3.0)).round(),
            ),
            _ => (r.range(-3.0, 3.0), r.range(-3.0, 3.0)),
        };
        let a = r.range(0.0, core::f32::consts::TAU);
        // The axes and the diagonals now and then, otherwise any direction.
        let a = if k % 7 == 0 {
            (k / 7 % 8) as f32 * core::f32::consts::FRAC_PI_4
        } else {
            a
        };
        let d = v(a.cos(), 0.0, a.sin());
        for shape in SHAPES {
            let c = v(x, foot(shape), z);
            casts += 1;
            if let Some(h) = inst.shape_cast(shape, c, c + d * 2.5) {
                bad.push(format!("{shape:?} from ({x}, {z}) along {d:?}: {h:?}"));
            }
        }
    }
    assert!(casts > 0);
    assert!(
        bad.is_empty(),
        "{} of {casts} slides caught:\n{}",
        bad.len(),
        bad[..bad.len().min(12)].join("\n")
    );
}

/// The graze tolerance is a hair, not a gap: a sphere that clips an edge by a
/// millimetre is still stopped by it, in front of the edge and tilted.
#[test]
fn a_sphere_that_clips_an_edge_by_a_millimetre_still_hits() {
    let blob = tri_floor_blob();
    let inst = MeshInstance::new(MeshCollider::parse(&blob).unwrap(), Mat34::IDENTITY);
    // The floor's edge x = -10 (z from -10 to 10) faces -X. A sphere 1 mm
    // lower than a tangent pass, moving +X along z = 0 from outside.
    for shape in [BALL, CAPSULE] {
        let y = foot(shape) - 1e-3;
        let hit = inst
            .shape_cast(shape, v(-13.0, y, 0.0), v(-9.0, y, 0.0))
            .unwrap_or_else(|| panic!("{shape:?} passed through the edge"));
        assert!(
            hit.t > 2.9 && hit.t < 3.0 && hit.normal.x < -0.01 && hit.normal.y > 0.9,
            "{shape:?}: {hit:?}"
        );
    }
}

// ---- moving a body with casts (the cookbook's "move a body with casts") ----

/// The cookbook's move: cast the body from `from` to `to` and land a skin
/// short of what it hits. A cast that starts inside something is blocked in
/// every direction (its start is the answer), so a body that is inside is
/// resolved with `penetration` first (the cookbook's push-out loop) and the
/// move waits.
fn move_with_cast(world: &World, shape: CastShape, from: Vec3, to: Vec3) -> Vec3 {
    // snippet: move-cast
    let dir = (to - from).normalized();
    match world.shape_cast(shape, from, to, LAYER_ALL) {
        // Inside already (pushed, or landed a rounding error deep): resolve
        // it first, then cast again. Never move from here.
        Some(hit) if hit.inside => from,
        // Stop a skin short of what it hits. A body that stops exactly on `t`
        // can end a rounding error inside, and the next cast from there is
        // blocked in every direction.
        Some(hit) => from + dir * (hit.t - 0.001).max(0.0),
        None => to,
    }
    // snippet: end
}

/// The same rule against a mesh (it is not in a `World`).
fn move_with_cast_mesh(inst: &MeshInstance, shape: CastShape, from: Vec3, to: Vec3) -> Vec3 {
    let dir = (to - from).normalized();
    match inst.shape_cast(shape, from, to) {
        Some(hit) if hit.inside => from,
        Some(hit) => from + dir * (hit.t - 0.001).max(0.0),
        None => to,
    }
}

/// Two directions along a plane of normal `n`.
fn tangents(n: Vec3) -> [Vec3; 2] {
    let axis = if n.y.abs() > 0.9 {
        v(1.0, 0.0, 0.0)
    } else {
        v(0.0, 1.0, 0.0)
    };
    let a = n.cross(axis).normalized();
    [a, n.cross(a).normalized()]
}

/// A body that lands by the cookbook's move (a skin short of the hit) is never
/// stuck: 20 000 random landings on an aligned floor, a turned crate, a
/// ramp and a mesh floor, each followed by casts along the surface and up,
/// and none is blocked at `t = 0`. Landing exactly on `t` is another story:
/// about one in six of those ends a rounding error inside, where every cast is
/// blocked (the hazard that makes the skin necessary).
#[test]
fn a_body_that_lands_a_skin_short_is_never_stuck() {
    let floor = [Solid::new(
        Aabb::new(v(-20.0, -1.0, -20.0), v(20.0, 0.0, 20.0)),
        1,
    )];
    let crate_ = [Solid::yawed(v(0.0, -0.5, 0.0), v(10.0, 0.5, 10.0), 0.4, 1)];
    let ramp = [ramp()];
    let blob = quad_floor_blob();
    let mesh = MeshInstance::new(MeshCollider::parse(&blob).unwrap(), Mat34::IDENTITY);
    let mut r = Rng(0x1357_9bdf);
    let (mut landed, mut blocked, mut unskinned_inside) = (0, Vec::new(), 0);
    for k in 0..20_000 {
        let scene = k % 4;
        let shape = SHAPES[(k / 4) % 3];
        // Where the body starts and where the cast is aimed: past the surface.
        let (x, z) = match scene {
            2 => (r.range(-0.6, 0.6), r.range(-1.0, 1.0)),
            3 => (r.range(-3.0, 3.0), r.range(-3.0, 3.0)),
            _ => (r.range(-4.0, 4.0), r.range(-4.0, 4.0)),
        };
        let y = r.range(2.0, 4.0);
        let (dx, dz) = if scene == 2 {
            (0.0, 0.0)
        } else {
            (r.range(-1.0, 1.0), r.range(-1.0, 1.0))
        };
        let (from, to) = (v(x, y, z), v(x + dx, -2.0, z + dz));
        let statics: &[Solid] = match scene {
            0 => &floor,
            1 => &crate_,
            _ => &ramp,
        };
        let (mut starts, mut refs) = ([0u16; 64], [0u16; 64]);
        let grid = StaticWorld::build(statics, 16.0, &mut starts, &mut refs).unwrap();
        let world = World {
            statics: grid,
            dynamics: &[],
        };
        let cast = |s: CastShape, a: Vec3, b: Vec3| {
            if scene == 3 {
                mesh.shape_cast(s, a, b)
            } else {
                world.shape_cast(s, a, b, LAYER_ALL)
            }
        };
        let Some(first) = cast(shape, from, to) else {
            continue;
        };
        if first.inside {
            continue;
        }
        let at = if scene == 3 {
            move_with_cast_mesh(&mesh, shape, from, to)
        } else {
            move_with_cast(&world, shape, from, to)
        };
        landed += 1;
        // The same landing without a skin: on `t` itself.
        let dir = (to - from).normalized();
        let bare = from + dir * first.t;
        if cast(shape, bare, bare).is_some() {
            unskinned_inside += 1;
        }
        let [a, b] = tangents(first.normal);
        let n = first.normal.normalized();
        for (what, d) in [
            ("along a", a),
            ("along -a", -a),
            ("along b", b),
            ("along -b", -b),
            ("along a + b", (a + b).normalized()),
            ("up", n),
            ("up and along", (n + a).normalized()),
        ] {
            if let Some(h) = cast(shape, at, at + d)
                && (h.inside || h.t <= 0.0)
            {
                blocked.push(format!(
                    "scene {scene} {shape:?} from {at:?} {what}: {h:?} (first hit {first:?})"
                ));
            }
        }
    }
    println!("landed {landed}, ended inside on `t` itself: {unskinned_inside}");
    assert!(landed > 18_000, "only {landed} landings hit the surface");
    assert!(
        blocked.is_empty(),
        "{} casts blocked after a skinned landing:\n{}",
        blocked.len(),
        blocked[..blocked.len().min(8)].join("\n")
    );
    assert!(
        unskinned_inside > 500,
        "the hazard the skin avoids was not reproduced: {unskinned_inside} of {landed}"
    );
}

/// A cast that starts a hair inside a solid is blocked in every direction,
/// and now says which way out: the nearest face, for a box too (it was a zero
/// vector). The rule the skin protects (ADR 0035 §18).
#[test]
fn a_box_that_starts_a_hair_inside_is_blocked_with_the_way_out() {
    let boxy = BOX;
    let blob = tri_floor_blob();
    let tri = MeshInstance::new(MeshCollider::parse(&blob).unwrap(), Mat34::IDENTITY);
    let solids = [
        (
            "aligned",
            Solid::new(Aabb::new(v(-5.0, -1.0, -5.0), v(5.0, 0.0, 5.0)), 1),
            v(0.0, 1.0, 0.0),
        ),
        (
            "turned",
            Solid::yawed(v(0.0, -0.5, 0.0), v(5.0, 0.5, 5.0), 0.4, 1),
            v(0.0, 1.0, 0.0),
        ),
        ("ramp", ramp(), unit(v(-1.0, 2.0, 0.0))),
    ];
    let dirs = [
        v(0.0, 1.0, 0.0),
        v(1.0, 0.0, 0.0),
        v(0.0, -1.0, 0.0),
        v(1.0, 1.0, 1.0),
    ];
    for (name, s, up) in solids {
        // 1e-6 deep into the top face (or the slope).
        let at = match name {
            "ramp" => v(0.25, on_slope(boxy, 0.25, 0.0) - 1e-5, 0.0),
            _ => v(0.0, 0.5 - 1e-6, 0.0),
        };
        assert!(s.overlaps_shape(boxy, at), "{name} {at:?}");
        for d in dirs {
            let h = shape_cast_solids(boxy, at, at + d, LAYER_ALL, &[s]).unwrap();
            assert!(h.inside && h.t == 0.0, "{name} {d:?}: {h:?}");
            assert!(h.normal.dot(up) > 0.99, "{name} {d:?}: {h:?}");
            assert!(
                s.penetration(boxy, at).is_some_and(|(n, _)| n == h.normal),
                "{name}: the cast and `penetration` disagree"
            );
        }
    }
    // A mesh triangle: the triangle's face.
    let at = v(-4.0, 0.5 - 1e-6, -3.0);
    for d in dirs {
        let h = tri.shape_cast(boxy, at, at + d).unwrap();
        assert!(
            h.inside && h.normal.dot(v(0.0, 1.0, 0.0)) > 0.99,
            "{d:?}: {h:?}"
        );
    }
    // Round shapes already said so.
    for shape in [BALL, CAPSULE] {
        let at = v(0.0, foot(shape) - 1e-4, 0.0);
        let s = solids[0].1;
        let h = shape_cast_solids(shape, at, at + v(1.0, 0.0, 0.0), LAYER_ALL, &[s]).unwrap();
        assert!(
            h.inside && h.normal.dot(v(0.0, 1.0, 0.0)) > 0.99,
            "{shape:?}: {h:?}"
        );
    }
}
