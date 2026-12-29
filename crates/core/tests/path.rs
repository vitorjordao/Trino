//! Paths through points (issue #338, ADR 0108).

use trino_core::Vec3;
use trino_core::path::{Path, PathShape};

const CORNER: [Vec3; 4] = [
    Vec3::new(0.0, 0.0, 0.0),
    Vec3::new(4.0, 0.0, 0.0),
    Vec3::new(4.0, 0.0, 3.0),
    Vec3::new(4.5, 1.0, 12.0),
];

fn dist(a: Vec3, b: Vec3) -> f32 {
    let d = b - a;
    d.dot(d).sqrt()
}

fn all(points: &[Vec3]) -> impl Iterator<Item = Path<&[Vec3]>> {
    [PathShape::Straight, PathShape::Smooth]
        .into_iter()
        .flat_map(move |shape| [false, true].map(|closed| Path::new(points, shape, closed)))
}

/// The way from the start of a segment to `t`, by a thousand small steps, in
/// 64 bits.
fn walked(path: &Path<&[Vec3]>, segment: usize, t: f32) -> f64 {
    let at = |i: u32| path.point(segment, t * (i as f32 / 1000.0)).unwrap();
    (0..1000)
        .map(|i| {
            let d = at(i + 1) - at(i);
            let sq = |v: f32| f64::from(v) * f64::from(v);
            (sq(d.x) + sq(d.y) + sq(d.z)).sqrt()
        })
        .sum()
}

#[test]
fn it_goes_through_its_points_to_the_bit_and_does_not_jump() {
    for path in all(&CORNER) {
        assert_eq!(path.segments(), if path.closed { 4 } else { 3 });
        for s in 0..path.segments() {
            assert_eq!(path.point(s, 0.0), Some(CORNER[s]));
            assert_eq!(path.point(s, 1.0), Some(CORNER[(s + 1) % 4]));
            // Past its ends it stays on them.
            assert_eq!(path.point(s, -0.5), Some(CORNER[s]));
            assert_eq!(path.point(s, 1.5), Some(CORNER[(s + 1) % 4]));
            // Beside its ends too, and no step is longer than the others by much.
            for (t, end) in [(1e-4, CORNER[s]), (1.0 - 1e-4, CORNER[(s + 1) % 4])] {
                assert!(dist(path.point(s, t).unwrap(), end) < 0.01, "{path:?} {s}");
            }
        }
        let none = path.segments();
        assert_eq!(
            (path.point(none, 0.5), path.direction(none, 0.5)),
            (None, None)
        );
        assert_eq!(path.segment_length(none), 0.0);
    }
}

/// The same curve by other sums, in 64 bits: Barry and Goldman's pyramid of
/// straight lines over the knots, a square root of the distance apart.
fn pyramid(p: [[f64; 3]; 4], t: f64) -> [f64; 3] {
    let far = |a: [f64; 3], b: [f64; 3]| {
        let sq: f64 = (0..3).map(|k| (b[k] - a[k]).powi(2)).sum();
        sq.sqrt().sqrt()
    };
    let mut knots = [0.0; 4];
    for i in 0..3 {
        knots[i + 1] = knots[i] + far(p[i], p[i + 1]);
    }
    let at = knots[1] + (knots[2] - knots[1]) * t;
    let mut row = p.to_vec();
    for (from, to) in [
        ([0, 1, 2], [1, 2, 3]),
        ([0, 1, 9], [2, 3, 9]),
        ([1, 9, 9], [2, 9, 9]),
    ] {
        row = (0..row.len() - 1)
            .map(|i| {
                let (a, b) = (knots[from[i]], knots[to[i]]);
                let s = (at - a) / (b - a);
                std::array::from_fn(|k| row[i][k] * (1.0 - s) + row[i + 1][k] * s)
            })
            .collect();
    }
    row[0]
}

/// It is the centripetal Catmull-Rom curve and no other one near it, also in
/// the first and the last segment of an open path, which go on straight.
#[test]
fn it_is_the_curve_that_other_sums_give() {
    let p = CORNER.map(|p| [p.x, p.y, p.z].map(f64::from));
    let on = |a: [f64; 3], b: [f64; 3]| std::array::from_fn(|k| 2.0 * a[k] - b[k]);
    // (Half way into each segment, from a program of its own.)
    let open = [
        [2.267_949, 0.0, -0.232_051],
        [4.187_836, -0.026_251, 1.226_631],
        [4.210_321, 0.420_642, 7.199_717],
    ];
    let round = [
        [1.976_555, -0.024_968, -0.531_665],
        [4.187_836, -0.026_251, 1.226_631],
        [4.454_536, 0.525_635, 8.288_439],
        [1.659_692, 0.568_58, 6.580_308],
    ];
    for (closed, halves) in [(false, &open[..]), (true, &round[..])] {
        let path = Path::new(&CORNER[..], PathShape::Smooth, closed);
        assert_eq!(path.segments(), halves.len());
        for (s, half) in halves.iter().enumerate() {
            let (a, b) = (p[s], p[(s + 1) % 4]);
            let before = if closed || s > 0 {
                p[(s + 3) % 4]
            } else {
                on(a, b)
            };
            let after = if closed || s < 2 {
                p[(s + 2) % 4]
            } else {
                on(b, a)
            };
            let near = |t: f32, want: [f64; 3]| {
                let is = path.point(s, t).unwrap();
                let off = (0..3).map(|k| (f64::from([is.x, is.y, is.z][k]) - want[k]).abs());
                let off = off.fold(0.0, f64::max);
                assert!(off < 2e-5, "{closed} {s} {t}: {is:?} {want:?}");
            };
            near(0.5, *half);
            for t in [0.1, 0.25, 0.5, 0.75, 0.9] {
                near(t, pyramid([before, a, b, after], f64::from(t)));
            }
        }
    }
}

/// A point written twice is a corner in a smooth path: the curve comes to it
/// straight from the point before and leaves straight for the next.
#[test]
fn a_point_written_twice_is_a_corner() {
    let [a, b, c, _] = CORNER;
    let twice = [a, b, b, c];
    let path = Path::new(&twice[..], PathShape::Smooth, false);
    let (arrives, leaves) = (path.direction(0, 1.0), path.direction(2, 0.0));
    assert!(arrives.unwrap().dot(Vec3::new(1.0, 0.0, 0.0)) > 0.9999);
    assert!(leaves.unwrap().dot(Vec3::new(0.0, 0.0, 1.0)) > 0.9999);
    // Once, it is not: the test above has the same points.
    let once = Path::new(&CORNER[..3], PathShape::Smooth, false);
    let (arrives, leaves) = (once.direction(0, 1.0), once.direction(1, 0.0));
    assert!(arrives.unwrap().dot(leaves.unwrap()) > 0.9999);
    // Nothing between the two; and beside them it does not slow down.
    assert_eq!(
        (path.segment_length(1), path.direction(1, 0.5)),
        (0.0, Some(Vec3::ZERO))
    );
    assert!(dist(path.point(0, 0.5).unwrap(), (a + b) * 0.5) < 1e-4);
    assert!((path.length() - 7.0).abs() < 1e-3, "{}", path.length());
    let at = path.at_distance(5.0).unwrap();
    assert!(at.segment == 2 && dist(at.position, Vec3::new(4.0, 0.0, 1.0)) < 1e-3);
}

/// As far apart as the module says, it is all numbers.
#[test]
fn points_far_from_each_other_are_numbers() {
    let far = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.2, 0.9]];
    let far = far.map(|[x, z]| Vec3::new(x, 0.0, z) * 7e17);
    for path in all(&far) {
        let around = path.length() / 7e17;
        assert!((2.5..4.5).contains(&around), "{path:?} {around}");
        for i in 0..=20 {
            let at = path.at_distance(path.length() * i as f32 / 20.0).unwrap();
            let len = at.direction.dot(at.direction);
            assert!((len - 1.0).abs() < 1e-3, "{at:?}");
            assert!(at.position.dot(at.position).is_finite(), "{at:?}");
        }
    }
}

/// The curve does not turn at a point: it arrives heading where it leaves.
#[test]
fn a_smooth_path_has_no_corner() {
    for path in all(&CORNER) {
        let joints = if path.closed { 4 } else { 2 };
        for s in 0..joints {
            let arrives = path.direction(s, 1.0).unwrap();
            let leaves = path.direction((s + 1) % 4, 0.0).unwrap();
            let same = arrives.dot(leaves);
            match path.shape {
                PathShape::Smooth => assert!(same > 0.9999, "{path:?} {s}: {same}"),
                PathShape::Straight => assert!(same < 0.999, "{path:?} {s}: {same}"),
            }
            // And the direction is the one the points take.
            for t in [0.1, 0.5, 0.9] {
                let (a, b) = (path.point(s, t - 0.001), path.point(s, t + 0.001));
                let way = (b.unwrap() - a.unwrap()).normalized();
                let said = path.direction(s, t).unwrap();
                assert!(way.dot(said) > 0.999, "{path:?} {s} {t}");
            }
        }
    }
}

/// A point close to its neighbor makes a uniform spline loop back; this one
/// goes on forward.
#[test]
fn uneven_points_make_no_loop() {
    let points = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(10.0, 0.0, 0.0),
        Vec3::new(10.2, 0.0, 0.2),
        Vec3::new(20.0, 0.0, 0.0),
    ];
    let path = Path::new(&points[..], PathShape::Smooth, false);
    for s in 0..3 {
        let mut last = f32::NEG_INFINITY;
        for i in 0..=100 {
            let x = path.point(s, i as f32 / 100.0).unwrap().x;
            assert!(x >= last, "{s} {i}: back from {last} to {x}");
            last = x;
        }
    }
}

#[test]
fn its_length_is_what_one_walks() {
    for path in all(&CORNER) {
        let mut sum = 0.0;
        for s in 0..path.segments() {
            let (len, walked) = (f64::from(path.segment_length(s)), walked(&path, s, 1.0));
            assert!(
                (len / walked - 1.0).abs() < 1e-4,
                "{path:?} {s}: {len} {walked}"
            );
            sum += walked;
        }
        assert!((f64::from(path.length()) / sum - 1.0).abs() < 1e-4);
    }
}

/// A distance leads to the place that is that far along the way, over the
/// corners and inside a curve, and never back.
#[test]
fn a_distance_along_it_is_an_even_walk() {
    for path in all(&CORNER) {
        let len = path.length();
        let step = len / 60.0;
        let mut last = path.at_distance(0.0).unwrap();
        assert_eq!((last.position, last.segment, last.t), (CORNER[0], 0, 0.0));
        for i in 1..=60 {
            let at = path.at_distance(step * i as f32).unwrap();
            assert!((at.segment, at.t) > (last.segment, last.t), "{path:?} {i}");
            assert_eq!(path.point(at.segment, at.t), Some(at.position));
            let before: f64 = (0..at.segment).map(|s| walked(&path, s, 1.0)).sum();
            let way = before + walked(&path, at.segment, at.t);
            let off = (way - f64::from(step * i as f32)).abs();
            assert!(off < f64::from(len) * 1e-4, "{path:?} {i}: {off} off");
            last = at;
        }
        // Past its ends it stays there.
        let end = if path.closed { CORNER[0] } else { CORNER[3] };
        for far in [len * 2.0, f32::INFINITY] {
            assert_eq!(path.at_distance(far).unwrap().position, end);
        }
        for before in [-1.0, f32::NEG_INFINITY, f32::NAN] {
            assert_eq!(path.at_distance(before).unwrap().position, CORNER[0]);
        }
    }
}

/// A point moves the segments beside it and the next ones, no other.
#[test]
fn a_point_moves_only_what_is_near() {
    let mut points: Vec<Vec3> = (0..8)
        .map(|i| Vec3::new(i as f32 * 2.0, 0.0, (i % 2) as f32))
        .collect();
    let sample = |p: &[Vec3]| -> Vec<Vec3> {
        let path = Path::new(p, PathShape::Smooth, false);
        (0..7).map(|s| path.point(s, 0.5).unwrap()).collect()
    };
    let before = sample(&points);
    points[4].y += 1.0;
    let after = sample(&points);
    let moved: Vec<usize> = (0..7).filter(|s| before[*s] != after[*s]).collect();
    assert_eq!(moved, [2, 3, 4, 5]);
}

/// Turned, moved and evenly scaled points: the same path, turned, moved and
/// scaled.
#[test]
fn it_follows_its_points_space() {
    let m = trino_core::Mat34::from_rotation_scale_translation(
        Vec3::new(0.4, 1.1, -0.3),
        Vec3::new(2.5, 2.5, 2.5),
        Vec3::new(7.0, -2.0, 3.0),
    );
    let there = CORNER.map(|p| m.transform_point(p));
    for (a, b) in all(&CORNER).zip(all(&there)) {
        for s in 0..a.segments() {
            for t in [0.0, 0.2, 0.7, 1.0] {
                let want = m.transform_point(a.point(s, t).unwrap());
                assert!(dist(want, b.point(s, t).unwrap()) < 1e-3);
            }
            let (la, lb) = (a.segment_length(s) * 2.5, b.segment_length(s));
            assert!((la / lb - 1.0).abs() < 1e-3);
        }
    }
}

#[test]
fn few_points_or_the_same_one_twice() {
    for path in all(&[]) {
        assert_eq!((path.segments(), path.length()), (0, 0.0));
        assert!(path.at_distance(1.0).is_none() && path.point(0, 0.0).is_none());
    }
    for path in all(&CORNER[..1]) {
        assert_eq!((path.segments(), path.length()), (0, 0.0));
        assert_eq!(path.at_distance(1.0).unwrap().position, CORNER[0]);
    }
    // Two points: straight in both shapes, there and back when closed.
    for path in all(&CORNER[..2]) {
        let back = if path.closed { 2.0 } else { 1.0 };
        assert!(
            (path.length() - 4.0 * back).abs() < 0.02,
            "{path:?} {}",
            path.length()
        );
        let mid = path.at_distance(2.0).unwrap().position;
        assert!(
            dist(mid, Vec3::new(2.0, 0.0, 0.0)) < 0.01,
            "{path:?} {mid:?}"
        );
        // (Where it turns back it stops, and is heading somewhere all the same.)
        for s in 0..path.segments() {
            let way = Vec3::new(1.0 - 2.0 * s as f32, 0.0, 0.0);
            for t in [0.0, 0.5, 1.0] {
                assert!(
                    path.direction(s, t).unwrap().dot(way) > 0.99,
                    "{path:?} {s} {t}"
                );
            }
        }
    }
    // The same place twice, and only that.
    let twice = [CORNER[0], CORNER[1], CORNER[1], CORNER[2]];
    for path in all(&twice).chain(all(&[CORNER[1]; 3])) {
        for s in 0..path.segments() {
            for i in 0..=10 {
                let p = path.point(s, i as f32 / 10.0).unwrap();
                let d = path.direction(s, i as f32 / 10.0).unwrap();
                assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
                assert!(d.dot(d) < 1.001, "{path:?} {s} {d:?}");
            }
        }
        assert!(path.length().is_finite());
        assert!(path.at_distance(path.length() * 0.5).is_some());
    }
}

/// The bits of a few samples: what a console's build must give too.
#[test]
fn the_bits_do_not_change() {
    let path = Path::new(&CORNER[..], PathShape::Smooth, true);
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |v: f32| h = (h ^ u64::from(v.to_bits())).wrapping_mul(0x100_0000_01b3);
    for i in 0..64 {
        let at = path.at_distance(i as f32 * 0.4).unwrap();
        for v in [at.position, at.direction] {
            [v.x, v.y, v.z].into_iter().for_each(&mut mix);
        }
        mix(at.t);
    }
    assert_eq!(h, 0x0ffc_39c0_ed38_78c5, "{h:#x}");
}
