//! Physics 2.2 (issue #181, ADR 0035 §19): penetration — how deep a sphere,
//! a Y-capsule or a box overlaps a solid, and which way is out. The answer
//! is the minimum translation: `Some` exactly when `overlaps_shape` says so
//! (one-way boxes never push), the unit normal points out of the solid, the
//! shape moved by `normal * depth` touches it, no shorter move frees it, and
//! the grid answers what a scan answers.

use trino_core::physics::{
    self, CastShape, MeshCollider, MeshInstance, Penetration, RampDir, SurfaceKind, World, deepest,
    overlap_shape_solids, penetration_mesh_scan, penetration_meshes, penetration_solids, push_out,
};
use trino_core::{Aabb, LAYER_ALL, Mat34, Solid, StaticWorld, Vec3};

mod common;
use common::meshes::{tcol, terrain};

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

/// How far past `depth` a move along the normal must go to be free of the
/// solid, and how far short of it the body must still overlap.
///
/// Measured over the 4 000 random cases of
/// `penetration_agrees_with_overlap_and_separates` (the extra move that frees
/// the body by bisection): at most 1.8e-7 past `depth`, and as little as
/// 1.3e-5 short of it (a turned box, whose normal comes out of the core's
/// `sqrt` with a relative error of 4.7e-6: that error times a depth up to
/// ~3 is the 1.4e-5 on the short side, and the long side is a few ulp of the
/// largest coordinate, 5 -> 4.8e-7 each). So `FREE` is four ulp of 5 and
/// `SHORT` is 7 times the largest shortfall: both tight enough to catch a
/// push that is wrong by a millimetre, loose enough to hold on every target.
const FREE: f32 = 2e-6;
const SHORT: f32 = 1e-4;

fn close(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

fn near(a: Vec3, b: Vec3, tol: f32) -> bool {
    close(a.x, b.x, tol) && close(a.y, b.y, tol) && close(a.z, b.z, tol)
}

/// The capsule of the acceptance scenes: radius 0.3, half segment 0.3.
const K: CastShape = CastShape::Capsule {
    radius: 0.3,
    height: 1.2,
};

fn cube() -> Solid {
    Solid::new(Aabb::from_center_half(Vec3::ZERO, v(1.0, 1.0, 1.0)), 1)
}

#[test]
fn a_moving_box_pushes_a_capsule_out_the_short_way() {
    // A floor far below keeps the grid non-empty; the box is dynamic.
    let floor = [Solid::new(
        Aabb::new(v(-50.0, -101.0, -50.0), v(50.0, -100.0, 50.0)),
        1,
    )];
    let (mut s, mut r) = (vec![], vec![]);
    let size = StaticWorld::size(&floor, 8.0).unwrap();
    s.resize(size.starts, 0);
    r.resize(size.refs, 0);
    let statics = StaticWorld::build(&floor, 8.0, &mut s, &mut r).unwrap();
    let c = v(0.0, 1.0, 0.0);
    let mut out = [Penetration {
        index: 0,
        normal: Vec3::ZERO,
        depth: 0.0,
    }; 4];
    // Frames: the box's centre moves 1.5, 1.1, 0.6 along X.
    for (frame, x) in [1.5f32, 1.1, 0.6].into_iter().enumerate() {
        let dynamics = [Solid::new(
            Aabb::from_center_half(v(x, 1.0, 0.0), v(1.0, 1.0, 1.0)),
            1,
        )];
        let world = World {
            statics,
            dynamics: &dynamics,
        };
        let n = world.penetration(K, c, LAYER_ALL, &mut out);
        match frame {
            0 => assert_eq!(n, 0, "no contact yet"),
            _ => {
                assert_eq!((n, out[0].index), (1, 1), "frame {frame}");
                let want = [0.0, 0.2, 0.7][frame];
                assert!(
                    near(out[0].normal, v(-1.0, 0.0, 0.0), 1e-4),
                    "frame {frame}"
                );
                assert!(close(out[0].depth, want, 1e-4), "{frame}: {}", out[0].depth);
                // The way out: touching after it (a hair more ends the
                // overlap), still overlapping a hair short of it.
                let hit = deepest(&out[..n]).unwrap();
                let past = c + hit.normal * (hit.depth + FREE);
                let short = c + hit.normal * (hit.depth - SHORT);
                assert!(!dynamics[0].overlaps_shape(K, past));
                assert!(dynamics[0].penetration(K, past).is_none());
                assert!(dynamics[0].overlaps_shape(K, short));
            }
        }
    }
    // Frame 2's other faces: +X 1.9, ±Y 1.6, ±Z 1.3 are all deeper.
    let b = Solid::new(
        Aabb::from_center_half(v(0.6, 1.0, 0.0), v(1.0, 1.0, 1.0)),
        1,
    );
    let moved = |n: Vec3, d: f32| !b.overlaps_shape(K, c + n * (d + 1e-4));
    assert!(moved(v(-1.0, 0.0, 0.0), 0.7));
    assert!(!moved(v(1.0, 0.0, 0.0), 1.5));
    assert!(moved(v(1.0, 0.0, 0.0), 1.9));
    assert!(moved(v(0.0, 1.0, 0.0), 1.6));
}

#[test]
fn a_turned_box_pushes_along_its_own_face() {
    let s = Solid::yawed(v(0.9, 1.0, 0.0), v(2.0, 1.0, 0.5), 30.0f32.to_radians(), 1);
    let c = v(0.0, 1.0, 0.0);
    let (n, d) = s.penetration(K, c).unwrap();
    assert!(near(n, v(-0.5, 0.0, -0.866), 2e-3), "{n:?}");
    assert!(close(d, 0.35, 2e-3), "{d}");
    // Moved out, it touches.
    assert!(!s.overlaps_shape(K, c + n * (d + FREE)));
    assert!(s.overlaps_shape(K, c + n * (d - SHORT)));
    // A box shape: the turned axes, not the bounds' faces (which would say
    // 1.8 along X).
    let b = CastShape::Box {
        half: v(0.3, 0.55, 0.3),
    };
    let (n, d) = s.penetration(b, c).unwrap();
    assert!(near(n, v(-0.5, 0.0, -0.866), 2e-3), "{n:?}");
    // Local centre (-0.779, -0.45); the -w face is at -0.5; the box's radius
    // along w is 0.3·0.5 + 0.3·0.866 = 0.41: 0.41 + 0.5 - 0.45 = 0.46.
    assert!(close(d, 0.46, 3e-3), "{d}");
    assert!(!s.overlaps_shape(b, c + n * (d + 1e-3)));
}

#[test]
fn ties_go_up_then_the_fixed_order() {
    let c = cube();
    let sphere = CastShape::Sphere { radius: 0.25 };
    // The exact centre: every face is 1 away: up.
    let (n, d) = c.penetration(sphere, Vec3::ZERO).unwrap();
    assert_eq!((n, d), (v(0.0, 1.0, 0.0), 1.25));
    // 0.5 from +X and +Z, 1 from the rest: +X before +Z.
    let (n, d) = c.penetration(sphere, v(0.5, 0.0, 0.5)).unwrap();
    assert_eq!((n, d), (v(1.0, 0.0, 0.0), 0.75));
    // −X before +X, −Z before +Z when the centre sits between.
    let (n, _) = c.penetration(sphere, v(0.0, 0.5, 0.0)).unwrap();
    assert_eq!(n, v(0.0, 1.0, 0.0), "+Y is 0.5 away, the others 1");
    // A box at the cube's centre: up, R = 0.5 + 1.
    let b = CastShape::Box {
        half: v(0.5, 0.5, 0.5),
    };
    assert_eq!(
        c.penetration(b, Vec3::ZERO).unwrap(),
        (v(0.0, 1.0, 0.0), 1.5)
    );
    // A turned box, a box shape at its centre where Y is the shallowest
    // way: up (+Y before −Y on the symmetric tie).
    let t45 = Solid::yawed(v(0.0, 1.0, 0.0), v(2.0, 1.0, 0.5), 45.0f32.to_radians(), 1);
    let flat = CastShape::Box {
        half: v(0.5, 0.1, 0.5),
    };
    let (n, d) = t45.penetration(flat, v(0.0, 1.0, 0.0)).unwrap();
    assert_eq!(n, v(0.0, 1.0, 0.0));
    assert!(close(d, 1.1, 1e-5), "{d}");
    // Where a turned axis is the shallowest and both its sides tie, the
    // first in the fixed order wins: −w (and u, whose radius is larger,
    // does not).
    let tall = CastShape::Box {
        half: v(0.5, 2.0, 0.5),
    };
    let (n, _) = t45.penetration(tall, v(0.0, 1.0, 0.0)).unwrap();
    let (ax, az) = t45.yaw.axis();
    assert!(near(n, v(az, 0.0, -ax), 1e-6), "{n:?}");
}

#[test]
fn ramps_push_along_the_slope() {
    let ramp = Solid::ramp(
        Aabb::new(v(0.0, 0.0, 0.0), v(4.0, 2.0, 4.0)),
        1,
        RampDir::PosX,
    );
    let ball = CastShape::Sphere { radius: 0.5 };
    let (n, d) = ramp.penetration(ball, v(2.0, 1.2, 2.0)).unwrap();
    assert!(near(n, v(-0.4472, 0.8944, 0.0), 2e-3), "{n:?}");
    assert!(close(d, 0.3211, 2e-3), "{d}");
    assert!(!ramp.overlaps_shape(ball, v(2.0, 1.2, 2.0) + n * (d + 1e-3)));
    // Inside the wedge: the bottom face is nearer (0.2) than the slope.
    let (n, d) = ramp.penetration(ball, v(3.0, 0.2, 2.0)).unwrap();
    assert!(
        near(n, v(0.0, -1.0, 0.0), 1e-5) && close(d, 0.7, 1e-5),
        "{n:?} {d}"
    );
    // A box on the slope: along the slope's normal or an axis, the shorter.
    let b = CastShape::Box {
        half: v(0.3, 0.3, 0.3),
    };
    let c = v(2.0, 1.2, 2.0);
    let (n, d) = ramp.penetration(b, c).unwrap();
    assert!(close(n.dot(n), 1.0, 1e-4) && d > 0.0);
    assert!(!ramp.overlaps_shape(b, c + n * (d + FREE)));
    assert!(ramp.overlaps_shape(b, c + n * (d - SHORT)));
    // Nothing above the slope.
    assert!(ramp.penetration(ball, v(2.0, 2.0, 2.0)).is_none());
}

#[test]
fn one_way_boxes_never_push() {
    let deck = Solid::one_way(Aabb::from_center_half(Vec3::ZERO, v(2.0, 0.5, 2.0)), 1);
    let ball = CastShape::Sphere { radius: 0.5 };
    assert!(deck.overlaps_shape(ball, Vec3::ZERO));
    assert!(deck.penetration(ball, Vec3::ZERO).is_none());
    let mut turned = Solid::yawed(Vec3::ZERO, v(2.0, 0.5, 2.0), 0.4, 1);
    turned.kind = SurfaceKind::OneWay;
    assert!(turned.penetration(ball, Vec3::ZERO).is_none());
    let mut out = [Penetration {
        index: 0,
        normal: Vec3::ZERO,
        depth: 0.0,
    }; 2];
    assert_eq!(
        penetration_solids(ball, Vec3::ZERO, LAYER_ALL, &[deck, turned], &mut out),
        0
    );
}

/// A random solid of every kind that pushes, around the origin.
fn random_solid(r: &mut Rng, kind: usize) -> Solid {
    let c = v(r.range(-1.0, 1.0), r.range(-0.5, 1.5), r.range(-1.0, 1.0));
    let h = v(r.range(0.4, 2.0), r.range(0.3, 1.5), r.range(0.4, 2.0));
    let deg = (kind % 4) as f32 * 90.0 + r.range(4.0, 86.0);
    match kind % 3 {
        0 => Solid::new(Aabb::from_center_half(c, h), 1),
        1 => Solid::yawed(c, h, deg.to_radians(), 1),
        _ => {
            let dirs = [RampDir::PosX, RampDir::NegX, RampDir::PosZ, RampDir::NegZ];
            Solid::ramp(Aabb::from_center_half(c, h), 1, dirs[kind % 4])
        }
    }
}

fn random_shape(r: &mut Rng, k: usize) -> CastShape {
    match k % 4 {
        0 => CastShape::Sphere {
            radius: r.range(0.1, 0.9),
        },
        1 => CastShape::Capsule {
            radius: r.range(0.1, 0.5),
            height: r.range(0.8, 2.4),
        },
        2 => CastShape::Box {
            half: v(r.range(0.1, 0.8), r.range(0.1, 1.0), r.range(0.1, 0.8)),
        },
        _ => CastShape::Sphere {
            radius: r.range(0.1, 0.4),
        },
    }
}

/// 64 directions spread over the sphere (a Fibonacci spiral).
fn directions() -> Vec<Vec3> {
    let golden = core::f32::consts::PI * (3.0 - 5.0f32.sqrt());
    (0..64)
        .map(|i| {
            let y = 1.0 - (i as f32 + 0.5) / 32.0;
            let rad = (1.0 - y * y).max(0.0).sqrt();
            let a = golden * i as f32;
            v(rad * a.cos(), y, rad * a.sin())
        })
        .collect()
}

#[test]
fn penetration_agrees_with_overlap_and_separates() {
    let mut r = Rng(0xFACE_FEED);
    let dirs = directions();
    let (mut hits, mut turned, mut ramps) = (0, 0, 0);
    for k in 0..4000 {
        let s = random_solid(&mut r, k);
        let shape = random_shape(&mut r, k / 3);
        let c = v(r.range(-2.5, 2.5), r.range(-1.5, 2.5), r.range(-2.5, 2.5));
        let got = s.penetration(shape, c);
        assert_eq!(
            got.is_some(),
            s.overlaps_shape(shape, c),
            "{k}: {shape:?} {c:?}"
        );
        let Some((n, depth)) = got else {
            continue;
        };
        hits += 1;
        turned += s.is_yawed() as usize;
        ramps += matches!(s.kind, SurfaceKind::Ramp(_)) as usize;
        assert!((n.dot(n) - 1.0).abs() < 1e-4, "{k}: |n|² = {}", n.dot(n));
        assert!(depth >= 0.0);
        // Past the depth by `FREE`, free; short of it by `SHORT`, still
        // overlapping, and so is every other direction (the push is the
        // shortest way out, to within what the arithmetic can say).
        assert!(
            !s.overlaps_shape(shape, c + n * (depth + FREE)),
            "{k}: {shape:?} at {c:?} still overlaps after {depth} along {n:?}"
        );
        if depth > 10.0 * SHORT {
            assert!(
                s.overlaps_shape(shape, c + n * (depth - SHORT)),
                "{k}: {shape:?} at {c:?} is free at {depth} - {SHORT}"
            );
            for &dir in &dirs {
                assert!(
                    s.overlaps_shape(shape, c + dir * (depth - SHORT)),
                    "{k}: {shape:?} at {c:?} is free along {dir:?} within {depth}"
                );
            }
        }
    }
    assert!(
        hits > 600 && turned > 150 && ramps > 100,
        "{hits} {turned} {ramps}"
    );
}

// ----------------------------------------------------- grid == scan ----

fn venue() -> Vec<Solid> {
    let mut r = Rng(0x1234_5678);
    (0..500)
        .map(|i| {
            let c = v(
                r.range(-200.0, 200.0),
                r.range(0.0, 8.0),
                r.range(-200.0, 200.0),
            );
            let h = v(r.range(0.5, 6.0), r.range(0.5, 4.0), r.range(0.5, 6.0));
            Solid::new(Aabb::from_center_half(c, h), 1 << (i % 4))
        })
        .collect()
}

/// The venue with every third solid turned, every ninth of those one-way,
/// and every seventh a ramp.
fn venue_mixed() -> Vec<Solid> {
    let dirs = [RampDir::PosX, RampDir::NegX, RampDir::PosZ, RampDir::NegZ];
    venue()
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            if i % 7 == 3 {
                return Solid::ramp(s.aabb, s.layer, dirs[i % 4]);
            }
            if i % 3 != 1 {
                return s;
            }
            let angle = ((i % 11 + 1) as f32 * 7.5).to_radians();
            let mut t = Solid::yawed(s.aabb.center(), s.aabb.half(), angle, s.layer);
            if (i / 3) % 9 == 8 {
                t.kind = SurfaceKind::OneWay;
            }
            t
        })
        .collect()
}

#[test]
fn grid_penetrations_equal_a_scan() {
    let blank = Penetration {
        index: 0,
        normal: Vec3::ZERO,
        depth: 0.0,
    };
    for solids in [venue(), venue_mixed()] {
        let size = StaticWorld::size(&solids, 16.0).unwrap();
        let (mut s, mut rf) = (vec![0u16; size.starts], vec![0u16; size.refs]);
        let grid = StaticWorld::build(&solids, 16.0, &mut s, &mut rf).unwrap();
        // A dynamic body or two after the statics.
        let dynamics = [
            Solid::new(
                Aabb::from_center_half(v(1.0, 1.0, 1.0), v(3.0, 2.0, 3.0)),
                1,
            ),
            Solid::yawed(v(2.0, 1.0, 0.0), v(3.0, 1.0, 1.0), 0.6, 2),
        ];
        let world = World {
            statics: grid,
            dynamics: &dynamics,
        };
        let all: Vec<Solid> = solids.iter().chain(dynamics.iter()).copied().collect();
        let mut rng = Rng(0xABBA);
        let mut found = 0;
        for k in 0..500 {
            // Centre the shape inside a random solid (or a dynamic one).
            let host = if k % 25 == 0 {
                all[500 + k % 2].aabb
            } else {
                solids[(rng.next() * 500.0) as usize % 500].aabb
            };
            let h = host.half();
            let c = host.center()
                + v(
                    rng.range(-1.2, 1.2) * h.x,
                    rng.range(-1.2, 1.2) * h.y,
                    rng.range(-1.2, 1.2) * h.z,
                );
            let shape = random_shape(&mut rng, k);
            let mask = [LAYER_ALL, 1, 6, 8][k % 4];
            for len in [1usize, 4, 32] {
                let (mut a, mut b) = (vec![blank; len], vec![blank; len]);
                let n = world.penetration(shape, c, mask, &mut a);
                let m = penetration_solids(shape, c, mask, &all, &mut b);
                assert_eq!(n, m, "{shape:?} {c:?} mask {mask} buffer {len}");
                assert_eq!(
                    a[..n.min(len)],
                    b[..m.min(len)],
                    "{shape:?} {c:?} buffer {len}"
                );
                if len == 32 {
                    // The static grid alone equals the scan of the statics.
                    let (mut g, mut sc) = ([blank; 32], [blank; 32]);
                    let ng = grid.penetration(shape, c, mask, &mut g);
                    let ns = penetration_solids(shape, c, mask, &solids, &mut sc);
                    assert_eq!(
                        (ng, g[..ng.min(32)].to_vec()),
                        (ns, sc[..ns.min(32)].to_vec())
                    );
                    // And it finds what the overlap query finds.
                    let mut ids = [0u16; 64];
                    let no = overlap_shape_solids(shape, c, mask, &all, &mut ids);
                    let pushers = ids[..no.min(64)]
                        .iter()
                        .filter(|&&i| !matches!(all[i as usize].kind, SurfaceKind::OneWay))
                        .count();
                    assert_eq!(n, pushers);
                    found += n;
                }
            }
        }
        assert!(found > 100, "the queries must find contacts: {found}");
    }
}

#[test]
fn the_deepest_contact_is_the_lowest_index_among_equals() {
    let p = |index, depth| Penetration {
        index,
        normal: v(0.0, 1.0, 0.0),
        depth,
    };
    assert_eq!(deepest(&[]), None);
    assert_eq!(
        deepest(&[p(3, 0.2), p(1, 0.5), p(2, 0.5), p(0, 0.1)])
            .unwrap()
            .index,
        1
    );
    let _ = physics::LAYER_DEFAULT;
}

// ---------------------------------------------------------------- meshes ----

/// A 10 × 10 floor at y 0 (two triangles wound up).
fn floor_blob() -> Vec<u8> {
    let verts = [
        v(-5.0, 0.0, -5.0),
        v(-5.0, 0.0, 5.0),
        v(5.0, 0.0, -5.0),
        v(5.0, 0.0, 5.0),
    ];
    tcol(&verts, &[[0, 1, 2], [2, 1, 3]])
}

/// A wall at x 2, 8 m tall, facing −X.
fn wall_blob() -> Vec<u8> {
    let verts = [
        v(2.0, 0.0, -5.0),
        v(2.0, 4.0, -5.0),
        v(2.0, 0.0, 5.0),
        v(2.0, 4.0, 5.0),
    ];
    tcol(&verts, &[[0, 2, 1], [1, 2, 3]])
}

fn pen(inst: &MeshInstance, shape: CastShape, c: Vec3) -> Option<Penetration> {
    inst.penetration(shape, c)
}

#[test]
fn a_floor_pushes_up() {
    let blob = floor_blob();
    let floor = MeshInstance::new(MeshCollider::parse(&blob).unwrap(), Mat34::IDENTITY);
    let ball = CastShape::Sphere { radius: 0.5 };
    let up = v(0.0, 1.0, 0.0);
    let p = pen(&floor, ball, v(1.0, 0.3, 1.0)).unwrap();
    assert!(
        near(p.normal, up, 1e-5) && close(p.depth, 0.2, 1e-5),
        "{p:?}"
    );
    // Sunk past it: it comes back up, from the front.
    let p = pen(&floor, ball, v(1.0, -0.1, 1.0)).unwrap();
    assert!(
        near(p.normal, up, 1e-5) && close(p.depth, 0.6, 1e-5),
        "{p:?}"
    );
    // The capsule's half segment is above its centre: 0.3 + 0.3 - 0.5 = 0.1.
    let p = pen(&floor, K, v(1.0, 0.5, 1.0)).unwrap();
    assert!(
        near(p.normal, up, 1e-5) && close(p.depth, 0.1, 1e-5),
        "{p:?}"
    );
    // A box: its half height 0.55 above the floor minus the centre's 0.4.
    let b = CastShape::Box {
        half: v(0.3, 0.55, 0.3),
    };
    let p = pen(&floor, b, v(1.0, 0.4, 1.0)).unwrap();
    assert!(
        near(p.normal, up, 1e-5) && close(p.depth, 0.15, 1e-5),
        "{p:?}"
    );
    // Over the diagonal both triangles are as deep: the lower one.
    let p = pen(&floor, ball, v(0.0, 0.3, 0.0)).unwrap();
    assert!(p.index == 0 && close(p.depth, 0.2, 1e-5), "{p:?}");
    // Not touching: nothing, and the triangle index is a real triangle.
    assert!(pen(&floor, ball, v(1.0, 0.6, 1.0)).is_none());
    assert!(p.index < 2);
}

#[test]
fn an_edge_pushes_round() {
    let blob = floor_blob();
    let floor = MeshInstance::new(MeshCollider::parse(&blob).unwrap(), Mat34::IDENTITY);
    let ball = CastShape::Sphere { radius: 0.5 };
    // Beside the floor's edge at x 5, 0.2 above it: the closest point is
    // the edge's (5, 0, 0), 0.36 away along (0.832, 0.555, 0).
    let p = pen(&floor, ball, v(5.3, 0.2, 0.0)).unwrap();
    assert!(near(p.normal, v(0.832, 0.555, 0.0), 2e-3), "{p:?}");
    assert!(close(p.depth, 0.5 - 0.3606, 2e-3), "{p:?}");
    let c = v(5.3, 0.2, 0.0) + p.normal * (p.depth + 1e-3);
    assert!(pen(&floor, ball, c).is_none());
}

fn instances(mesh: MeshCollider<'_>) -> Vec<MeshInstance<'_>> {
    vec![
        MeshInstance::new(mesh, Mat34::IDENTITY),
        MeshInstance::new(
            mesh,
            Mat34::from_rotation_scale_translation(
                v(0.2, 0.7, -0.1),
                v(1.5, 0.8, 1.2),
                v(3.0, -1.0, 2.0),
            ),
        ),
    ]
}

#[test]
fn mesh_penetrations_through_the_bvh_equal_the_brute_force() {
    let blob = terrain();
    let mesh = MeshCollider::parse(&blob).unwrap();
    let mut r = Rng(0x00DD_BA11);
    let mut found = 0;
    for inst in instances(mesh) {
        for k in 0..600 {
            let c = v(r.range(-7.0, 7.0), r.range(-1.0, 1.2), r.range(-7.0, 7.0));
            let shape = random_shape(&mut r, k);
            let fast = inst.penetration(shape, c);
            let slow = penetration_mesh_scan(shape, c, &inst);
            assert_eq!(fast, slow, "{shape:?} at {c:?}");
            let mut tris = [0u32; 4];
            let touching = inst.overlap_shape(shape, c, &mut tris);
            assert_eq!(fast.is_some(), touching > 0, "{shape:?} at {c:?}");
            if let Some(p) = fast {
                found += 1;
                assert!(
                    p.depth >= 0.0 && (p.normal.dot(p.normal) - 1.0).abs() < 1e-4,
                    "{p:?}"
                );
                // The deepest triangle is among the overlapped ones.
                let mut all = vec![0u32; 512];
                let n = inst.overlap_shape(shape, c, &mut all);
                assert!(all[..n].contains(&(p.index as u32)));
            }
        }
    }
    assert!(found > 300, "{found}");
}

#[test]
fn the_deepest_mesh_wins_and_ties_go_to_the_first() {
    let (fb, wb) = (floor_blob(), wall_blob());
    let floor = MeshInstance::new(MeshCollider::parse(&fb).unwrap(), Mat34::IDENTITY);
    let wall = MeshInstance::new(MeshCollider::parse(&wb).unwrap(), Mat34::IDENTITY);
    let ball = CastShape::Sphere { radius: 0.5 };
    // 0.2 off the floor and 0.3 in front of the wall: the wall is deeper.
    let c = v(1.8, 0.3, 0.0);
    let (mi, p) = penetration_meshes(ball, c, &[&floor, &wall]).unwrap();
    assert_eq!(mi, 1);
    assert!(
        near(p.normal, v(-1.0, 0.0, 0.0), 1e-4) && close(p.depth, 0.3, 1e-4),
        "{p:?}"
    );
    // The same mesh twice: a tie goes to the first.
    assert_eq!(penetration_meshes(ball, c, &[&wall, &wall]).unwrap().0, 0);
    assert!(penetration_meshes(ball, v(0.0, 3.0, 0.0), &[&floor, &wall]).is_none());
}

/// The game's resolve loop (docs/COOKBOOK.md): take the deepest contact,
/// move by its depth plus a skin, ask again; four rounds settle a corner.
#[test]
fn a_corner_settles_in_four_rounds() {
    let (fb, wb) = (floor_blob(), wall_blob());
    let floor = MeshInstance::new(MeshCollider::parse(&fb).unwrap(), Mat34::IDENTITY);
    let wall = MeshInstance::new(MeshCollider::parse(&wb).unwrap(), Mat34::IDENTITY);
    let meshes = [&floor, &wall];
    for shape in [CastShape::Sphere { radius: 0.5 }, K] {
        let mut c = v(1.8, 0.3, 0.0);
        let mut rounds = 0;
        while let Some((_, p)) = penetration_meshes(shape, c, &meshes) {
            c += p.normal * (p.depth + 1e-4);
            rounds += 1;
            assert!(rounds <= 4, "{shape:?} did not settle: {c:?}");
        }
        assert!(rounds >= 2, "both the wall and the floor push: {rounds}");
        assert!(floor.penetration(shape, c).is_none() && wall.penetration(shape, c).is_none());
        // It rests in the corner: 0.5 from the wall, its feet on the floor.
        let (r, half) = match shape {
            CastShape::Sphere { radius } => (radius, radius),
            _ => (0.3, 0.6),
        };
        assert!(close(c.x, 2.0 - r, 1e-3) && close(c.y, half, 1e-3), "{c:?}");
    }
}

/// The cookbook's resolve loop (`docs/COOKBOOK.md`, "Push a body out of what
/// moved into it"): where the body ends and whether it is still inside
/// something.
fn resolve(world: &World, shape: CastShape, mut at: Vec3) -> (Vec3, bool) {
    // snippet: push-out
    let mut found = [Penetration {
        index: 0,
        normal: Vec3::ZERO,
        depth: 0.0,
    }; 8];
    // Ask with the body grown by its skin, so what it only touches (a wall it
    // rests against) is part of the answer, and take the shortest move that
    // clears all the contacts at once: a corner or a groove has a way out
    // that pushing out of one face at a time only crawls toward.
    let skinned = shape.grown(0.001);
    for _ in 0..4 {
        let n = world.penetration(skinned, at, LAYER_ALL, &mut found);
        if n == 0 {
            break;
        }
        at += push_out(&found[..n.min(found.len())], 0.0001);
    }
    // Still inside something after four rounds: a body pinched between two
    // solids that face each other closer than it is wide has nowhere to go,
    // each push moves it into the other. `at` is the last push; crush the
    // body, or leave it.
    let pinched = world.penetration(shape, at, LAYER_ALL, &mut []) > 0;
    // snippet: end
    (at, pinched)
}

/// The game's resolve loop for a body something moved into
/// (docs/COOKBOOK.md): a beam turned 30° is dropped onto a capsule, and the
/// loop moves it out the short way, along the beam's own face.
#[test]
fn the_resolve_loop_pushes_a_body_out_of_a_moved_box() {
    let floor = [Solid::new(
        Aabb::new(v(-10.0, -1.0, -10.0), v(10.0, 0.0, 10.0)),
        1,
    )];
    let (mut starts, mut refs) = ([0u16; 16], [0u16; 16]);
    let statics = StaticWorld::build(&floor, 10.0, &mut starts, &mut refs).unwrap();
    let beam = [Solid::yawed(
        v(0.6, 1.0, 0.0),
        v(2.0, 1.0, 0.5),
        30.0f32.to_radians(),
        1,
    )];
    let world = World {
        statics,
        dynamics: &beam,
    };
    let shape = K;
    let body = v(0.2, 0.6, 0.1);
    assert!(
        world.penetration(shape, body, LAYER_ALL, &mut []) > 0,
        "the beam is on the body"
    );
    let (at, pinched) = resolve(&world, shape, body);
    assert!(!pinched, "a beam on one side leaves room: {at:?}");
    let mut found = [Penetration {
        index: 0,
        normal: Vec3::ZERO,
        depth: 0.0,
    }; 8];
    assert_eq!(
        world.penetration(shape, at, LAYER_ALL, &mut found),
        0,
        "settled: {at:?}"
    );
    // Out along the beam's face (its local Z axis, (sin 30°, cos 30°) in
    // XZ), a short move and not up over the beam.
    let moved = at - body;
    assert!(close(moved.y, 0.0, 2e-3), "{moved:?}");
    let along_face = moved.x * 0.5 + moved.z * 0.866;
    assert!(close(
        along_face.abs(),
        (moved.x * moved.x + moved.z * moved.z).sqrt(),
        5e-3
    ));
    assert!(moved.x * moved.x + moved.z * moved.z < 1.0, "{moved:?}");
}

/// Pinched between two solids closer than the body is wide, the loop gives
/// up after four rounds and says so: `pinched`, the body left on the last
/// push (still inside one wall, by about the skin), never a hang and never
/// a body shot across the level.
#[test]
fn the_resolve_loop_reports_a_body_pinched_between_two_solids() {
    // Two walls 0.4 m apart; the capsule is 0.6 m wide.
    let walls = [
        Solid::new(Aabb::new(v(-5.0, -5.0, -5.0), v(-0.2, 10.0, 5.0)), 1),
        Solid::new(Aabb::new(v(0.2, -5.0, -5.0), v(5.0, 10.0, 5.0)), 1),
    ];
    let (mut starts, mut refs) = ([0u16; 32], [0u16; 32]);
    let statics = StaticWorld::build(&walls, 10.0, &mut starts, &mut refs).unwrap();
    let world = World {
        statics,
        dynamics: &[],
    };
    for x in [-0.05, 0.0, 0.05] {
        let start = v(x, 2.0, 0.0);
        let (at, pinched) = resolve(&world, K, start);
        assert!(pinched, "x {x}: {at:?}");
        // The pushes alternate by about the 0.1 m of overlap on each side:
        // the body stays between the walls and does not creep.
        assert!(at.x.abs() < 0.2 && close(at.y, 2.0, 1e-5), "x {x}: {at:?}");
    }
    // The same two walls wide enough apart: settled.
    let wide = [
        Solid::new(Aabb::new(v(-5.0, -5.0, -5.0), v(-0.4, 10.0, 5.0)), 1),
        Solid::new(Aabb::new(v(0.4, -5.0, -5.0), v(5.0, 10.0, 5.0)), 1),
    ];
    let statics = StaticWorld::build(&wide, 10.0, &mut starts, &mut refs).unwrap();
    let world = World {
        statics,
        dynamics: &[],
    };
    let (at, pinched) = resolve(&world, K, v(0.0, 2.0, 0.0));
    assert!(!pinched && near(at, v(0.0, 2.0, 0.0), 1e-6), "{at:?}");
    // One wall that moved onto the body: pushed clear, settled.
    let (at, pinched) = resolve(&world, K, v(-0.3, 2.0, 0.0));
    assert!(!pinched && at.x > -0.1, "{at:?}");
}

// ---- push_out: the shortest move that clears every contact ----

fn contact(n: Vec3, depth: f32) -> Penetration {
    Penetration {
        index: 0,
        normal: n,
        depth,
    }
}

#[test]
fn push_out_is_the_shortest_move_that_clears_every_contact() {
    let skin = 0.01;
    // Nothing: no move. One: its own push.
    assert_eq!(push_out(&[], skin), Vec3::ZERO);
    assert!(near(
        push_out(&[contact(v(0.0, 1.0, 0.0), 0.2)], skin),
        v(0.0, 0.21, 0.0),
        1e-6
    ));
    // A floor and a wall at right angles: each takes its own axis.
    let corner = [
        contact(v(0.0, 1.0, 0.0), 0.2),
        contact(v(-1.0, 0.0, 0.0), 0.1),
    ];
    assert!(near(push_out(&corner, skin), v(-0.11, 0.21, 0.0), 1e-6));
    // A floor and two walls: the three axes.
    let cube = [
        contact(v(0.0, 1.0, 0.0), 0.2),
        contact(v(-1.0, 0.0, 0.0), 0.1),
        contact(v(0.0, 0.0, 1.0), 0.05),
    ];
    assert!(near(push_out(&cube, skin), v(-0.11, 0.21, 0.06), 1e-6));
    // A groove 60 degrees wide: each face is cleared by its depth, along
    // the axis, and the move is shorter than doing them one at a time.
    let h = 30.0f32.to_radians();
    let (n1, n2) = (v(h.cos(), h.sin(), 0.0), v(-h.cos(), h.sin(), 0.0));
    let m = push_out(&[contact(n1, 0.02), contact(n2, 0.02)], 0.0);
    assert!(close(m.dot(n1), 0.02, 1e-6) && close(m.dot(n2), 0.02, 1e-6));
    assert!(
        close(m.x, 0.0, 1e-6) && close(m.y, 0.02 / h.sin(), 1e-6),
        "{m:?}"
    );
    // A contact another one already clears does not move the body twice:
    // the floor's push (0.21 up) leaves the wall tilted away from it clear.
    let tilted = [
        contact(v(0.0, 1.0, 0.0), 0.2),
        contact(v(0.1, 0.995, 0.0), 0.1),
    ];
    let m = push_out(&tilted, skin);
    assert!(near(m, v(0.0, 0.21, 0.0), 1e-6), "{m:?}");
    // Contacts that face each other have no way out: the deepest one's push.
    let walls = [
        contact(v(1.0, 0.0, 0.0), 0.1),
        contact(v(-1.0, 0.0, 0.0), 0.12),
    ];
    assert!(near(push_out(&walls, skin), v(-0.13, 0.0, 0.0), 1e-6));
    // Only the first eight are read, and every one of them is cleared.
    let many = [contact(v(0.0, 1.0, 0.0), 0.1); 12];
    assert!(near(push_out(&many, 0.0), v(0.0, 0.1, 0.0), 1e-6));
}

// ---- grooves: a body in an acute corner has a way out ----

/// A vertical groove of interior angle `deg` along Z: two ramps that rise
/// away from the line `x = 0, y = 0`, each `8 m` long in X.
fn groove(deg: f32) -> [Solid; 2] {
    let slope = (90.0 - deg * 0.5).to_radians().tan();
    let top = 8.0 * slope;
    [
        Solid::ramp(
            Aabb::new(v(0.0, 0.0, -4.0), v(8.0, top, 4.0)),
            1,
            RampDir::PosX,
        ),
        Solid::ramp(
            Aabb::new(v(-8.0, 0.0, -4.0), v(0.0, top, 4.0)),
            1,
            RampDir::NegX,
        ),
    ]
}

/// The lowest height of the shape on the groove's axis that overlaps neither
/// face.
fn groove_rest(solids: &[Solid; 2], shape: CastShape) -> f32 {
    let touching = |y: f32| {
        solids
            .iter()
            .any(|s| s.overlaps_shape(shape, v(0.0, y, 0.0)))
    };
    let (mut lo, mut hi) = (0.5f32, 20.0f32);
    assert!(touching(lo) && !touching(hi));
    while hi.to_bits() - lo.to_bits() > 1 {
        let m = f32::from_bits(lo.to_bits() + (hi.to_bits() - lo.to_bits()) / 2);
        if touching(m) {
            lo = m;
        } else {
            hi = m;
        }
    }
    hi
}

/// The cookbook's loop leaves a body sunk into an acute groove outside both
/// faces, never `pinched`: it has a free way out, up the groove (the pushes
/// of the two faces alone alternate and converge by `cos` of the angle
/// between them, too slowly for four rounds in a narrow groove).
#[test]
fn a_body_sunk_into_an_acute_groove_gets_out() {
    let boxy = CastShape::Box {
        half: v(0.3, 0.5, 0.3),
    };
    let ball = CastShape::Sphere { radius: 0.5 };
    let mut bad = Vec::new();
    // Interior angle, how deep the body is sunk (m): a frame of gravity at
    // 60 Hz sinks it 2.7 mm; 2 and 10 cm are a crate dropped on it.
    for (deg, sunk) in [
        (90.0f32, 0.02f32),
        (60.0, 0.02),
        (60.0, 0.1),
        (45.0, 0.0027),
        (45.0, 0.02),
        (30.0, 0.0027),
        (30.0, 0.02),
    ] {
        let solids = groove(deg);
        let (mut starts, mut refs) = ([0u16; 32], [0u16; 32]);
        let statics = StaticWorld::build(&solids, 16.0, &mut starts, &mut refs).unwrap();
        let world = World {
            statics,
            dynamics: &[],
        };
        for shape in [ball, K, boxy] {
            let rest = groove_rest(&solids, shape);
            let start = v(0.0, rest - sunk, 0.0);
            assert!(world.penetration(shape, start, LAYER_ALL, &mut []) > 0);
            let (at, pinched) = resolve(&world, shape, start);
            let left = world.penetration(shape, at, LAYER_ALL, &mut []);
            // Out along the groove: up, not sideways, and by the way out
            // plus the skin on each face (the skin's share along the axis is
            // `0.001 / sin(deg/2)`).
            let up = 0.001 / (deg * 0.5).to_radians().sin();
            if pinched
                || left > 0
                || at.x.abs() > 1e-4
                || at.y < rest - 1e-5
                || at.y > rest + up + 2e-3
            {
                bad.push(format!(
                    "{deg} deg sunk {sunk} {shape:?}: pinched {pinched} left {left} at {at:?} (rest {rest})"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A groove that runs down into a wall (a 1:2 ramp, 63.4 degrees between
/// its slope and the wall), the body sunk 5 cm.
#[test]
fn a_body_sunk_into_a_ramp_and_a_wall_gets_out() {
    let solids = [
        // Rises toward -X: high at x = -4, low at x = 0 ... the wall at x = 1.
        Solid::ramp(
            Aabb::new(v(-4.0, 0.0, -4.0), v(1.0, 2.5, 4.0)),
            1,
            RampDir::NegX,
        ),
        Solid::new(Aabb::new(v(1.0, -1.0, -4.0), v(2.0, 8.0, 4.0)), 1),
    ];
    let (mut starts, mut refs) = ([0u16; 32], [0u16; 32]);
    let statics = StaticWorld::build(&solids, 16.0, &mut starts, &mut refs).unwrap();
    let world = World {
        statics,
        dynamics: &[],
    };
    let ball = CastShape::Sphere { radius: 0.5 };
    for shape in [ball, K] {
        // The lowest the shape can rest against the wall on the slope.
        let touching = |c: Vec3| solids.iter().any(|s| s.overlaps_shape(shape, c));
        let x = 1.0
            - match shape {
                CastShape::Sphere { radius } => radius,
                _ => 0.3,
            };
        let (mut lo, mut hi) = (0.0f32, 6.0f32);
        assert!(touching(v(x, lo, 0.0)) && !touching(v(x, hi, 0.0)));
        for _ in 0..60 {
            let m = 0.5 * (lo + hi);
            if touching(v(x, m, 0.0)) {
                lo = m;
            } else {
                hi = m;
            }
        }
        let start = v(x, hi - 0.05, 0.0);
        assert!(world.penetration(shape, start, LAYER_ALL, &mut []) > 0);
        let (at, pinched) = resolve(&world, shape, start);
        let left = world.penetration(shape, at, LAYER_ALL, &mut []);
        assert!(!pinched && left == 0, "{shape:?}: {at:?} left {left}");
        assert!(at.y > start.y && at.y < start.y + 0.5, "{shape:?}: {at:?}");
    }
}

/// What a real pinch looks like: two faces that face each other closer than
/// the body is wide, and a floor under a ceiling. There is no way out, the
/// loop says so, and the body stays between them (no creep, no shot across
/// the level).
#[test]
fn a_body_between_opposing_faces_is_still_pinched() {
    let cases: [(&str, [Solid; 2], Vec3); 3] = [
        (
            "two parallel walls 0.4 apart",
            [
                Solid::new(Aabb::new(v(-5.0, -5.0, -5.0), v(-0.2, 10.0, 5.0)), 1),
                Solid::new(Aabb::new(v(0.2, -5.0, -5.0), v(5.0, 10.0, 5.0)), 1),
            ],
            v(0.0, 2.0, 0.0),
        ),
        (
            "a floor and a ceiling 0.8 apart",
            [
                Solid::new(Aabb::new(v(-5.0, -1.0, -5.0), v(5.0, 0.0, 5.0)), 1),
                Solid::new(Aabb::new(v(-5.0, 0.8, -5.0), v(5.0, 2.0, 5.0)), 1),
            ],
            v(0.0, 0.4, 0.0),
        ),
        (
            "two turned walls 0.8 apart",
            [
                // Thin along the local X axis `(cos, 0, -sin)`, 0.8 apart.
                Solid::yawed(
                    v(-0.5 * 0.955_336, 0.0, 0.5 * 0.295_520),
                    v(0.1, 5.0, 6.0),
                    0.3,
                    1,
                ),
                Solid::yawed(
                    v(0.5 * 0.955_336, 0.0, -0.5 * 0.295_520),
                    v(0.1, 5.0, 6.0),
                    0.3,
                    1,
                ),
            ],
            v(0.0, 0.0, 0.0),
        ),
    ];
    for (name, solids, start) in cases {
        let (mut starts, mut refs) = ([0u16; 32], [0u16; 32]);
        let statics = StaticWorld::build(&solids, 16.0, &mut starts, &mut refs).unwrap();
        let world = World {
            statics,
            dynamics: &[],
        };
        let shape = CastShape::Sphere { radius: 0.5 };
        let (at, pinched) = resolve(&world, shape, start);
        assert!(pinched, "{name}: {at:?}");
        assert!(
            (at - start).dot(at - start) < 1.0,
            "{name}: crept to {at:?}"
        );
    }
}

// ---- closed and thin meshes (ADR 0035 §19: front contacts first) ----

/// A closed box mesh 10 × `thick` × 10 m whose top face is at y = `top`,
/// every triangle wound outward.
fn slab_blob(top: f32, thick: f32) -> Vec<u8> {
    let (lo, hi, h) = (top - thick, top, 5.0);
    let verts = [
        v(-h, lo, -h),
        v(h, lo, -h),
        v(h, lo, h),
        v(-h, lo, h),
        v(-h, hi, -h),
        v(h, hi, -h),
        v(h, hi, h),
        v(-h, hi, h),
    ];
    let quads = [
        [0u16, 1, 2, 3],
        [4, 5, 6, 7],
        [0, 1, 5, 4],
        [1, 2, 6, 5],
        [2, 3, 7, 6],
        [3, 0, 4, 7],
    ];
    let centre = v(0.0, (lo + hi) * 0.5, 0.0);
    let mut tris = Vec::new();
    for q in quads {
        for (a, b, c) in [(q[0], q[1], q[2]), (q[0], q[2], q[3])] {
            let (pa, pb, pc) = (verts[a as usize], verts[b as usize], verts[c as usize]);
            let (e1, e2) = (pb - pa, pc - pa);
            let n = v(
                e1.y * e2.z - e1.z * e2.y,
                e1.z * e2.x - e1.x * e2.z,
                e1.x * e2.y - e1.y * e2.x,
            );
            tris.push(if n.dot(pa - centre) >= 0.0 {
                [a, b, c]
            } else {
                [a, c, b]
            });
        }
    }
    tcol(&verts, &tris)
}

fn solid_mesh(blob: &[u8]) -> MeshInstance<'_> {
    MeshInstance::new(MeshCollider::parse(blob).unwrap(), Mat34::IDENTITY)
}

/// The three shapes of the closed-mesh tests, each at a height where its
/// centre is `above` the slab's top face.
fn shapes_at(y: f32) -> [(CastShape, Vec3); 3] {
    [
        (CastShape::Sphere { radius: 0.5 }, v(0.0, y, 0.0)),
        (K, v(0.0, y, 0.0)),
        (
            CastShape::Box {
                half: v(0.3, 0.5, 0.3),
            },
            v(0.0, y, 0.0),
        ),
    ]
}

/// A slab thinner than the shape's overlap, seen from above and from below,
/// pushes the way the shape came from: the near face, never the far one.
#[test]
fn a_thin_closed_slab_pushes_out_the_near_face() {
    for thick in [0.05f32, 0.01] {
        let blob = slab_blob(0.0, thick);
        let slab = solid_mesh(&blob);
        // Sphere r 0.5 at y 0.3: +Y by 0.20 (the slab is 0.35 under it).
        let p = slab
            .penetration(CastShape::Sphere { radius: 0.5 }, v(0.0, 0.3, 0.0))
            .unwrap();
        assert!(
            near(p.normal, v(0.0, 1.0, 0.0), 1e-5) && close(p.depth, 0.2, 1e-5),
            "{thick}: {p:?}"
        );
        // Capsule (axis ±0.3): centre 0.5 above the top, depth 0.3 + 0.3 - 0.5.
        let p = slab.penetration(K, v(0.0, 0.5, 0.0)).unwrap();
        assert!(
            near(p.normal, v(0.0, 1.0, 0.0), 1e-5) && close(p.depth, 0.1, 1e-5),
            "{thick}: {p:?}"
        );
        // Box half-y 0.5 at y 0.3: its bottom is 0.2 under the top face.
        let boxs = CastShape::Box {
            half: v(0.3, 0.5, 0.3),
        };
        let p = slab.penetration(boxs, v(0.0, 0.3, 0.0)).unwrap();
        assert!(
            near(p.normal, v(0.0, 1.0, 0.0), 1e-5) && close(p.depth, 0.2, 1e-5),
            "{thick}: {p:?}"
        );
        // From below: the mirror, -Y by 0.20 through the bottom face.
        let bottom = -thick;
        let p = slab
            .penetration(CastShape::Sphere { radius: 0.5 }, v(0.0, bottom - 0.3, 0.0))
            .unwrap();
        assert!(
            near(p.normal, v(0.0, -1.0, 0.0), 1e-5) && close(p.depth, 0.2, 1e-5),
            "{thick}: {p:?}"
        );
        let p = slab.penetration(K, v(0.0, bottom - 0.5, 0.0)).unwrap();
        assert!(
            near(p.normal, v(0.0, -1.0, 0.0), 1e-5) && close(p.depth, 0.1, 1e-5),
            "{thick}: {p:?}"
        );
        let p = slab.penetration(boxs, v(0.0, bottom - 0.3, 0.0)).unwrap();
        assert!(
            near(p.normal, v(0.0, -1.0, 0.0), 1e-5) && close(p.depth, 0.2, 1e-5),
            "{thick}: {p:?}"
        );
        // The BVH answers what the brute force answers, and moving out by
        // the depth leaves the slab.
        for (shape, c) in shapes_at(0.3).into_iter().chain(shapes_at(bottom - 0.3)) {
            let p = slab.penetration(shape, c).unwrap();
            assert_eq!(Some(p), penetration_mesh_scan(shape, c, &slab));
            assert!(
                slab.penetration(shape, c + p.normal * (p.depth + 1e-4))
                    .is_none()
            );
        }
    }
}

/// A one-sided floor seen from behind (a deep penetration: the centre under
/// it) still pushes up: with no front contact the behind one is taken.
#[test]
fn a_one_sided_floor_pushes_a_body_under_it_back_up() {
    let blob = floor_blob();
    let floor = solid_mesh(&blob);
    let up = v(0.0, 1.0, 0.0);
    // r 0.5 and the centre 0.2 under the plane: 0.7.
    let p = floor
        .penetration(CastShape::Sphere { radius: 0.5 }, v(1.0, -0.2, 1.0))
        .unwrap();
    assert!(
        near(p.normal, up, 1e-5) && close(p.depth, 0.7, 1e-5),
        "{p:?}"
    );
    // The capsule's reach along the normal adds its half segment: 0.8.
    let p = floor.penetration(K, v(1.0, -0.2, 1.0)).unwrap();
    assert!(
        near(p.normal, up, 1e-5) && close(p.depth, 0.8, 1e-5),
        "{p:?}"
    );
    // The box: half-y 0.5, h·|n| - s = 0.7.
    let boxs = CastShape::Box {
        half: v(0.3, 0.5, 0.3),
    };
    let p = floor.penetration(boxs, v(1.0, -0.2, 1.0)).unwrap();
    assert!(
        near(p.normal, up, 1e-5) && close(p.depth, 0.7, 1e-5),
        "{p:?}"
    );
}

/// The centre inside a closed mesh: every contact is a behind one and the
/// shallowest wins, the nearest way out (the face the centre is closest to).
#[test]
fn inside_a_closed_mesh_the_nearest_face_is_the_way_out() {
    let blob = slab_blob(0.0, 1.0);
    let slab = solid_mesh(&blob);
    let ball = CastShape::Sphere { radius: 0.5 };
    let p = slab.penetration(ball, v(0.0, -0.2, 0.0)).unwrap();
    assert!(
        near(p.normal, v(0.0, 1.0, 0.0), 1e-5) && close(p.depth, 0.7, 1e-5),
        "{p:?}"
    );
    let p = slab.penetration(ball, v(0.0, -0.8, 0.0)).unwrap();
    assert!(
        near(p.normal, v(0.0, -1.0, 0.0), 1e-5) && close(p.depth, 0.7, 1e-5),
        "{p:?}"
    );
    for c in [v(0.0, -0.2, 0.0), v(0.0, -0.8, 0.0)] {
        let p = slab.penetration(ball, c).unwrap();
        assert_eq!(Some(p), penetration_mesh_scan(ball, c, &slab));
        assert!(
            slab.penetration(ball, c + p.normal * (p.depth + 1e-4))
                .is_none()
        );
    }
}

/// Two faces of one mesh at a concave corner (a floor and a wall): both are
/// front contacts, so the deepest wins and the loop takes the other next.
#[test]
fn a_concave_corner_in_one_mesh_takes_the_deepest_front_face() {
    let verts = [
        v(-5.0, 0.0, -5.0),
        v(-5.0, 0.0, 5.0),
        v(2.0, 0.0, -5.0),
        v(2.0, 0.0, 5.0),
        v(2.0, 4.0, -5.0),
        v(2.0, 4.0, 5.0),
    ];
    // The floor faces +Y, the wall (x = 2) faces -X.
    let blob = tcol(&verts, &[[0, 1, 2], [2, 1, 3], [2, 3, 4], [4, 3, 5]]);
    let inst = solid_mesh(&blob);
    let ball = CastShape::Sphere { radius: 0.5 };
    // 0.2 over the floor and 0.2 from the wall: floor 0.3, wall 0.3, a tie:
    // the lowest triangle (the floor's).
    let p = inst.penetration(ball, v(1.8, 0.2, 0.0)).unwrap();
    assert!(
        near(p.normal, v(0.0, 1.0, 0.0), 1e-5) && close(p.depth, 0.3, 1e-5),
        "{p:?}"
    );
    // 0.4 over the floor, 0.2 from the wall: the wall's 0.3 is deeper.
    let p = inst.penetration(ball, v(1.8, 0.4, 0.0)).unwrap();
    assert!(
        near(p.normal, v(-1.0, 0.0, 0.0), 1e-5) && close(p.depth, 0.3, 1e-5),
        "{p:?}"
    );
    assert_eq!(
        Some(p),
        penetration_mesh_scan(ball, v(1.8, 0.4, 0.0), &inst)
    );
}

/// Across meshes a front contact beats a behind one: a body inside a thick
/// slab and in front of a floor is pushed out by the floor.
#[test]
fn across_meshes_a_front_contact_beats_a_behind_one() {
    let (sb, fb) = (slab_blob(0.0, 1.0), floor_blob());
    let slab = solid_mesh(&sb);
    let floor = MeshInstance::new(
        MeshCollider::parse(&fb).unwrap(),
        Mat34::from_rotation_scale_translation(Vec3::ZERO, v(1.0, 1.0, 1.0), v(0.0, -0.5, 0.0)),
    );
    let ball = CastShape::Sphere { radius: 0.5 };
    let c = v(0.0, -0.2, 0.0);
    let (mi, p) = penetration_meshes(ball, c, &[&slab, &floor]).unwrap();
    assert_eq!(mi, 1, "{p:?}");
    assert!(
        near(p.normal, v(0.0, 1.0, 0.0), 1e-5) && close(p.depth, 0.2, 1e-5),
        "{p:?}"
    );
    // Alone, the slab's behind contact is all there is.
    let (mi, p) = penetration_meshes(ball, c, &[&slab]).unwrap();
    assert_eq!(mi, 0);
    assert!(close(p.depth, 0.7, 1e-5), "{p:?}");
}

// ---- a concave closed mesh: an inner face must not push the body deeper ----

/// A closed L made of two planks 0.1 m thick, extruded 4 m along Z: the floor
/// plank `x in 0..3, y in 0..0.1` and the wall plank `x in 0..0.1, y in
/// 0..3`, joined at the origin. The faces are wound outward, so the wall
/// plank's inner face (x = 0.1, from y = 0.1 up) faces +X, over the floor.
fn l_blob() -> Vec<u8> {
    let prof = [
        (0.0f32, 0.0f32),
        (3.0, 0.0),
        (3.0, 0.1),
        (0.1, 0.1),
        (0.1, 3.0),
        (0.0, 3.0),
    ];
    let (z0, z1) = (-2.0f32, 2.0f32);
    let mut verts = Vec::new();
    for &(x, y) in &prof {
        verts.push(v(x, y, z0));
        verts.push(v(x, y, z1));
    }
    let n = prof.len();
    let mut tris = Vec::new();
    // Sides: edge i -> i + 1 of the counter-clockwise profile, normal (dy, -dx).
    for i in 0..n {
        let j = (i + 1) % n;
        let (a0, a1) = ((2 * i) as u16, (2 * i + 1) as u16);
        let (b0, b1) = ((2 * j) as u16, (2 * j + 1) as u16);
        tris.push([a0, b0, b1]);
        tris.push([a0, b1, a1]);
    }
    // Caps: the profile as a fan from its first point (it sees every other),
    // wound +Z at z1 and -Z at z0.
    for k in 1..n - 1 {
        let (a, b) = ((2 * k) as u16, (2 * (k + 1)) as u16);
        tris.push([1, a + 1, b + 1]);
        tris.push([0, b, a]);
    }
    tcol(&verts, &tris)
}

/// The resolve loop on one mesh: the deepest contact, moved by its depth
/// plus a skin, at most `rounds` times.
fn leave_mesh(inst: &MeshInstance, shape: CastShape, mut c: Vec3, rounds: usize) -> (Vec3, bool) {
    for _ in 0..rounds {
        let Some(p) = inst.penetration(shape, c) else {
            return (c, true);
        };
        c += p.normal * (p.depth + 1e-3);
    }
    (c, inst.penetration(shape, c).is_none())
}

/// With the centre inside the floor plank of a closed concave L, in front of
/// the plane of the wall plank's inner face, that face used to win and push
/// the body deeper into the floor, and on a thin plank the next round left
/// through the far side. The body must come out of the side it is nearest to.
#[test]
fn inside_a_concave_closed_mesh_an_inner_face_does_not_push_deeper() {
    let blob = l_blob();
    let l = solid_mesh(&blob);
    let boxy = CastShape::Box {
        half: v(0.3, 0.5, 0.3),
    };
    let mut bad = Vec::new();
    for shape in [CastShape::Sphere { radius: 0.5 }, K, boxy] {
        // The shape's lowest point below its centre.
        let foot = match shape {
            CastShape::Sphere { radius } => radius,
            CastShape::Capsule { height, .. } => height * 0.5,
            CastShape::Box { half } => half.y,
        };
        // 0.07 is nearer the top, 0.03 nearer the underside, 0.05 is a tie
        // (the lowest triangle wins): that one only has to come out.
        for (y, up) in [(0.07f32, Some(true)), (0.03, Some(false)), (0.05, None)] {
            for x in [0.35f32, 0.6, 1.0] {
                let start = v(x, y, 0.0);
                assert!(l.penetration(shape, start).is_some());
                let (end, out) = leave_mesh(&l, shape, start, 8);
                let side_ok = match up {
                    // On top of the floor plank (or beyond the wall, not below it).
                    Some(true) => end.y >= 0.1 + foot - 2e-3,
                    // Under it: the body's top is below the plank's underside.
                    Some(false) => end.y <= -foot + 2e-3,
                    None => end.y >= 0.1 + foot - 2e-3 || end.y <= -foot + 2e-3,
                };
                if !out || !side_ok {
                    bad.push(format!("{shape:?} from {start:?}: ended {end:?} out {out}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The push is continuous as the centre crosses a face plane of a convex
/// closed mesh: 0.499, 0.500, 0.501 either side of the +X face, all +X.
#[test]
fn the_push_is_continuous_across_the_face_plane_of_a_closed_mesh() {
    let blob = slab_blob(0.0, 1.0);
    let slab = solid_mesh(&blob);
    let ball = CastShape::Sphere { radius: 0.5 };
    let mut last = None;
    for x in [5.002f32, 5.001, 5.0, 4.999, 4.998] {
        let p = slab.penetration(ball, v(x, -0.5, 0.0)).unwrap();
        assert!(near(p.normal, v(1.0, 0.0, 0.0), 1e-4), "x {x}: {p:?}");
        assert!(close(p.depth, 0.5 - (x - 5.0), 2e-5), "x {x}: {p:?}");
        if let Some(prev) = last {
            assert!(
                close(p.depth - prev, 0.001, 3e-5),
                "x {x}: {prev} -> {}",
                p.depth
            );
        }
        last = Some(p.depth);
    }
}
