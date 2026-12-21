//! Physics 2.2 (issue #181, ADR 0035 §19): penetration — how deep a sphere,
//! a Y-capsule or a box overlaps a solid, and which way is out. The answer
//! is the minimum translation: `Some` exactly when `overlaps_shape` says so
//! (one-way boxes never push), the unit normal points out of the solid, the
//! shape moved by `normal * depth` touches it, no shorter move frees it, and
//! the grid answers what a scan answers.

use trino_core::physics::{
    self, CastShape, Penetration, RampDir, SurfaceKind, World, deepest, overlap_shape_solids,
    penetration_solids,
};
use trino_core::{Aabb, LAYER_ALL, Solid, StaticWorld, Vec3};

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
                let past = c + hit.normal * (hit.depth + 1e-4);
                let short = c + hit.normal * (hit.depth - 1e-3);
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
    assert!(!s.overlaps_shape(K, c + n * (d + 1e-3)));
    assert!(s.overlaps_shape(K, c + n * (d - 1e-2)));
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
    assert!(!ramp.overlaps_shape(b, c + n * (d + 1e-3)));
    assert!(ramp.overlaps_shape(b, c + n * (d - 1e-2)));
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
        // A hair past the depth, free.
        let tol = if s.is_yawed() { 2e-3 } else { 1e-3 };
        assert!(
            !s.overlaps_shape(shape, c + n * (depth + tol)),
            "{k}: {shape:?} at {c:?} still overlaps after {depth} along {n:?}"
        );
        // A hair short of it, not yet (solids with a flat way out; a round
        // shape's push is along the line to the closest point, which is the
        // shortest way, so it holds there too).
        if depth > 2e-2 {
            assert!(
                s.overlaps_shape(shape, c + n * (depth - 1e-2)),
                "{k}: {shape:?} at {c:?} is free at {depth} - 1e-2"
            );
            // Minimality: no sampled direction frees it with a shorter move.
            for &dir in &dirs {
                assert!(
                    s.overlaps_shape(shape, c + dir * (depth - 1e-2)),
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
