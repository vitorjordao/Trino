//! A run of a kit along a path (issue #370, ADR 0126): whole segments at even
//! distances, stretched a little to fill the length, turned along the path,
//! following the ground by slope or by steps, variants picked by seed.
//!
//! A pure function: the same run, path and seed give the same pieces on every
//! host. Segments are modeled along +X with their origin in the middle of
//! their floor; on a slope a segment is sheared, not pitched, so its ends stay
//! vertical and two segments still meet face to face.

use trino_core::math3d::{atan2, sqrt};
use trino_core::path::{Path, PathShape};
use trino_core::rng::Rng;
use trino_core::{Mat34, Vec3};

use crate::kit::Run;

/// The most segments a run is laid with: a path and a segment length from a
/// file must not ask for millions (40 m walls take a dozen or two).
pub const MAX_SEGMENTS: usize = 1024;

/// How the segments follow heights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Follow {
    /// Sheared along the path's own heights.
    #[default]
    Path,
    /// Sheared along the ground under each joint (the path's height where
    /// there is none).
    Slope,
    /// Level, each at the lower of the ground under its two joints.
    Step,
}

/// What a run is made from.
pub struct RunInput<'a> {
    /// The path's points, in the world.
    pub points: &'a [Vec3],
    pub shape: PathShape,
    pub closed: bool,
    pub run: &'a Run,
    /// A segment's length along +X ([`Run::length`], else the kit's
    /// footprint width).
    pub length: f32,
    /// A segment's thickness along Z, for the miter at a turn.
    pub depth: f32,
    /// The cap's thickness along Z (0 without one): what opens on the outside
    /// of a turn when the cap is wider than its segment.
    pub cap_depth: f32,
    pub seed: u32,
    pub follow: Follow,
    /// The ground's height under a point of the path, when it is known.
    pub ground: Option<&'a dyn Fn(Vec3) -> Option<f32>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PieceKind {
    Segment,
    Cap,
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub prefab: String,
    pub kind: PieceKind,
    /// Where it is, its stretch and shear included.
    pub matrix: Mat34,
}

/// A place where two segments meet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    pub at: Vec3,
    /// The turn between them, degrees.
    pub turn: f32,
    /// The widest opening, meters.
    pub gap: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Expanded {
    pub pieces: Vec<Piece>,
    pub joints: Vec<Joint>,
    /// What `scene check` says: sharp bends, stretches past the limit, gaps.
    pub problems: Vec<String>,
}

/// A part of the path filled with whole segments.
struct Span {
    from: f32,
    len: f32,
}

#[derive(Clone, Copy)]
struct Laid {
    /// The joints at its ends.
    a: Vec3,
    b: Vec3,
    /// Its heading, level, length 1.
    h: Vec3,
    /// Level length between the joints.
    flat: f32,
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

fn size(v: Vec3) -> f32 {
    sqrt(v.dot(v))
}

fn cross_y(a: Vec3, b: Vec3) -> f32 {
    a.z * b.x - a.x * b.z
}

/// The turn from `a` to `b`, degrees, both level and of length 1.
fn turn_degrees(a: Vec3, b: Vec3) -> f32 {
    atan2(cross_y(a, b).abs(), a.dot(b)).to_degrees()
}

/// The corners of a path that are sharper than `max_turn`: the distance of
/// each along it. A doubled point (a zero-length segment) is a corner like any
/// other, and the documented way to make one on a smooth path.
fn corners(path: &Path<&[Vec3]>, max_turn: f32) -> Vec<f32> {
    // The segments that go somewhere, each with the distance of its end.
    let mut along = 0.0;
    let mut real: Vec<(usize, f32)> = Vec::new();
    for i in 0..path.segments() {
        let len = path.segment_length(i);
        along += len;
        if len > 1e-4 {
            real.push((i, along));
        }
    }
    let mut out = Vec::new();
    for (k, &(i, end)) in real.iter().enumerate() {
        let next = match real.get(k + 1) {
            Some(&(j, _)) => j,
            None if path.closed => real[0].0,
            None => break,
        };
        let (Some(a), Some(b)) = (path.direction(i, 1.0), path.direction(next, 0.0)) else {
            continue;
        };
        let (a, b) = (flat(a).normalized(), flat(b).normalized());
        if turn_degrees(a, b) > max_turn {
            out.push(if k + 1 == real.len() { 0.0 } else { end });
        }
    }
    out.sort_by(f32::total_cmp);
    out
}

/// The spans between the sharp corners (one, without any).
fn spans(path: &Path<&[Vec3]>, max_turn: f32) -> Vec<Span> {
    let total = path.length();
    let corners = corners(path, max_turn);
    let mut marks: Vec<f32> = Vec::new();
    if path.closed {
        if corners.is_empty() {
            return vec![Span {
                from: 0.0,
                len: total,
            }];
        }
        marks.extend(&corners);
        marks.push(corners[0] + total);
    } else {
        marks.push(0.0);
        marks.extend(corners.iter().filter(|&&c| c > 0.0 && c < total));
        marks.push(total);
    }
    marks
        .windows(2)
        .map(|w| Span {
            from: w[0],
            len: w[1] - w[0],
        })
        .filter(|s| s.len > 1e-3)
        .collect()
}

/// How many whole segments of `length` fill `len` with the least stretch.
fn count(len: f32, length: f32) -> usize {
    let lower = (len / length).floor().max(1.0) as usize;
    let off = |n: usize| (len / (n as f32 * length) - 1.0).abs();
    if off(lower + 1) < off(lower) {
        lower + 1
    } else {
        lower
    }
}

fn hash(text: &str) -> u64 {
    trino_core::asset_id(text) as u64
}

/// Expand a run. Nothing, with a problem, for a path of fewer than two points
/// or a run without segments.
pub fn expand(input: &RunInput) -> Expanded {
    let mut out = Expanded::default();
    let run = input.run;
    let length = input.length;
    let path = Path::new(input.points, input.shape, input.closed);
    if path.segments() == 0 || path.length() < 1e-3 || run.segments.is_empty() {
        out.problems
            .push(format!("run `{}`: its path needs two points", run.name));
        return out;
    }
    let total = path.length();
    let finite = |p: &Vec3| p.x.is_finite() && p.y.is_finite() && p.z.is_finite();
    if !input.points.iter().all(finite) || !total.is_finite() {
        out.problems.push(format!(
            "run `{}`: a point of its path is not a number, or is too far",
            run.name
        ));
        return out;
    }
    // (`!(x > 0.0)` refuses a NaN length too.)
    if length.is_nan() || length <= 0.0 || total / length > MAX_SEGMENTS as f32 {
        out.problems.push(format!(
            "run `{}`: {total:.0} m of path in segments of {length} m is past the limit of \
             {MAX_SEGMENTS} segments",
            run.name
        ));
        return out;
    }
    let at = |d: f32| {
        let d = if input.closed && d > total {
            d - total
        } else {
            d
        };
        path.at_distance(d).map_or(Vec3::ZERO, |p| p.position)
    };
    let height = |p: Vec3| {
        let ground = match input.follow {
            Follow::Path => None,
            _ => input.ground.and_then(|g| g(p)),
        };
        ground.unwrap_or(p.y)
    };
    let mut laid = Vec::new();
    for span in spans(&path, run.max_turn) {
        let n = count(span.len, length);
        let stretch = span.len / (n as f32 * length) - 1.0;
        if stretch.abs() > run.stretch + 1e-4 {
            out.problems.push(format!(
                "run `{}`: {:.2} m of path divide into segments of {length} m only with a \
                 {:.0}% stretch (limit {:.0}%)",
                run.name,
                span.len,
                stretch * 100.0,
                run.stretch * 100.0
            ));
        }
        for i in 0..n {
            let step = span.len / n as f32;
            let joint = |k: usize| {
                let mut p = at(span.from + step * k as f32);
                p.y = height(p);
                p
            };
            let (a, b) = (joint(i), joint(i + 1));
            let way = flat(b - a);
            let flat_len = size(way);
            if flat_len < 1e-3 {
                continue;
            }
            laid.push(Laid {
                a,
                b,
                h: way * (1.0 / flat_len),
                flat: flat_len,
            });
        }
    }
    if laid.is_empty() {
        out.problems
            .push(format!("run `{}`: its path is too short", run.name));
        return out;
    }
    let n = laid.len();
    let joints = if input.closed { n } else { n - 1 };
    // How far each end reaches past its joint, so that two pieces that turn
    // meet at the outer corner: by a piece's own depth, so segments and caps
    // each have their own. Their tops overlap there by `depth * tan(turn / 2)`:
    // what a bend of `max_turn` overlaps is what the kit accepts, and a
    // sharper one is reported.
    let miter = |depth: f32| {
        let mut extend = vec![[0.0f32; 2]; n];
        for i in 0..joints {
            let j = (i + 1) % n;
            let (a, b) = (laid[i].h, laid[j].h);
            let tan_half = cross_y(a, b).abs() / (1.0 + a.dot(b)).max(0.1);
            let e = (depth * 0.5 * tan_half).min(length * 0.5);
            extend[i][1] = e;
            extend[j][0] = e;
        }
        extend
    };
    let place = |extend: &[[f32; 2]]| {
        let mut matrices = Vec::with_capacity(n);
        for (l, e) in laid.iter().zip(extend) {
            let (a, b) = (l.a, l.b);
            let rise = match input.follow {
                Follow::Step => 0.0,
                _ => (b.y - a.y) / l.flat,
            };
            let len = l.flat + e[0] + e[1];
            // The middle, along the level and up the slope from the first joint.
            let along = (l.flat + e[1] - e[0]) * 0.5;
            let floor = match input.follow {
                Follow::Step => a.y.min(b.y),
                _ => a.y + rise * along,
            };
            let x = Vec3::new(l.h.x, rise, l.h.z) * (len / length);
            let z = Vec3::new(-l.h.z, 0.0, l.h.x);
            let t = Vec3::new(a.x + l.h.x * along, floor, a.z + l.h.z * along);
            matrices.push(matrix(x, z, t));
        }
        matrices
    };
    let extend = miter(input.depth);
    let matrices = place(&extend);
    let cap_extend = miter(input.cap_depth);
    let caps = place(&cap_extend);
    // The joints, and how wide each opens: at the segment's faces and at the
    // cap's.
    let faces = [
        (&matrices, input.depth * 0.5),
        (&caps, input.cap_depth * 0.5),
    ];
    for i in 0..joints {
        let j = (i + 1) % n;
        let bisector = (laid[i].h + laid[j].h).normalized();
        let mut gap = 0.0f32;
        for (of, half) in faces {
            if half <= 0.0 {
                continue;
            }
            for side in [half, -half] {
                let end = of[i].transform_point(Vec3::new(length * 0.5, 0.0, side));
                let start = of[j].transform_point(Vec3::new(-length * 0.5, 0.0, side));
                let mut open = flat(start - end).dot(bisector);
                if input.follow != Follow::Step {
                    open = open.max((start.y - end.y).abs());
                }
                gap = gap.max(open);
            }
        }
        let turn = turn_degrees(laid[i].h, laid[j].h);
        let at = laid[i].b;
        if turn > run.max_turn + 0.5 {
            out.problems.push(format!(
                "run `{}`: a bend of {turn:.0} degrees at ({:.1}, {:.1}, {:.1}) needs a corner \
                 part (max_turn {})",
                run.name, at.x, at.y, at.z, run.max_turn
            ));
        }
        if gap > run.max_gap {
            out.problems.push(format!(
                "run `{}`: a joint at ({:.1}, {:.1}, {:.1}) opens {gap:.2} m (limit {} m)",
                run.name, at.x, at.y, at.z, run.max_gap
            ));
        }
        out.joints.push(Joint { at, turn, gap });
    }
    // Variants by seed, none beside itself.
    let mut rng = Rng::new(u64::from(input.seed) ^ (hash(&run.name) << 32));
    let v = run.segments.len() as u64;
    let mut picks: Vec<u64> = Vec::with_capacity(n);
    for i in 0..n {
        let before = picks.last().copied();
        let first = (input.closed && i + 1 == n && i > 0).then(|| picks[0]);
        let mut free: Vec<u64> = (0..v)
            .filter(|&k| Some(k) != before && Some(k) != first)
            .collect();
        if free.is_empty() {
            free = (0..v).filter(|&k| Some(k) != before).collect();
            if first.is_some() && v > 1 {
                out.problems.push(format!(
                    "run `{}`: a closed run of {n} segments with {v} variants puts one beside \
                     itself",
                    run.name
                ));
            }
        }
        if free.is_empty() {
            free.push(0);
        }
        picks.push(free[(rng.next_u64() % free.len() as u64) as usize]);
    }
    for ((m, over), &pick) in matrices.iter().zip(&caps).zip(&picks) {
        out.pieces.push(Piece {
            prefab: run.segments[pick as usize].clone(),
            kind: PieceKind::Segment,
            matrix: *m,
        });
        if let Some(cap) = &run.cap {
            out.pieces.push(Piece {
                prefab: cap.clone(),
                kind: PieceKind::Cap,
                matrix: *over,
            });
        }
    }
    if let Some(end) = run.ends.as_ref().filter(|_| !input.closed) {
        // Each reaches out from the path's end along its own +X.
        let (first, last) = (laid[0], laid[n - 1]);
        let floor = |l: Laid, p: Vec3| {
            if input.follow == Follow::Step {
                l.a.y.min(l.b.y)
            } else {
                p.y
            }
        };
        for (l, p, h) in [(first, first.a, -first.h), (last, last.b, last.h)] {
            let z = Vec3::new(-h.z, 0.0, h.x);
            out.pieces.push(Piece {
                prefab: end.clone(),
                kind: PieceKind::End,
                matrix: matrix(h, z, Vec3::new(p.x, floor(l, p), p.z)),
            });
        }
    }
    out
}

/// The matrix with columns `x`, up, `z` and the place `t`.
fn matrix(x: Vec3, z: Vec3, t: Vec3) -> Mat34 {
    Mat34 {
        m: [
            [x.x, 0.0, z.x, t.x],
            [x.y, 1.0, z.y, t.y],
            [x.z, 0.0, z.z, t.z],
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(segments: &[&str]) -> Run {
        Run {
            name: "wall".into(),
            segments: segments.iter().map(|s| s.to_string()).collect(),
            cap: Some("cap".into()),
            ends: Some("end".into()),
            max_turn: 12.0,
            length: None,
            depth: None,
            max_gap: 0.03,
            stretch: 0.1,
        }
    }

    /// A quarter circle of radius 26 m (40.8 m of way) climbing 4 m.
    fn curve() -> Vec<Vec3> {
        (0..=8)
            .map(|i| {
                let t = i as f32 / 8.0;
                let a = t * core::f32::consts::FRAC_PI_2;
                let (s, c) = (trino_core::math3d::sin(a), trino_core::math3d::cos(a));
                Vec3::new(26.0 * s, 4.0 * t, 26.0 * (1.0 - c))
            })
            .collect()
    }

    fn input<'a>(points: &'a [Vec3], r: &'a Run, seed: u32) -> RunInput<'a> {
        RunInput {
            points,
            shape: PathShape::Smooth,
            closed: false,
            run: r,
            length: 3.0,
            depth: 0.5,
            cap_depth: 0.6,
            seed,
            follow: Follow::Path,
            ground: None,
        }
    }

    fn segments(e: &Expanded) -> Vec<&Piece> {
        e.pieces
            .iter()
            .filter(|p| p.kind == PieceKind::Segment)
            .collect()
    }

    #[test]
    fn forty_meters_on_a_curve_up_a_slope_leave_no_gap() {
        let r = run(&["a", "b", "c"]);
        let points = curve();
        let e = expand(&input(&points, &r, 7));
        assert!(e.problems.is_empty(), "{:?}", e.problems);
        let segments = segments(&e);
        assert_eq!(segments.len(), 14);
        assert_eq!(e.pieces.len(), 14 * 2 + 2);
        assert_eq!(e.joints.len(), 13);
        for j in &e.joints {
            assert!(j.gap <= r.max_gap, "{j:?}");
            assert!(j.turn > 1.0 && j.turn < r.max_turn, "{j:?}");
        }
        // No variant beside itself.
        for w in segments.windows(2) {
            assert_ne!(w[0].prefab, w[1].prefab);
        }
        // Each end of the way is reached: the first and last segments' ends.
        let first = segments[0]
            .matrix
            .transform_point(Vec3::new(-1.5, 0.0, 0.0));
        let last = segments[13]
            .matrix
            .transform_point(Vec3::new(1.5, 0.0, 0.0));
        assert!(size(first - points[0]) < 0.05, "{first:?}");
        assert!(size(last - points[8]) < 0.05, "{last:?}");
    }

    /// FNV-1a over each piece's prefab and matrix bits, and each joint.
    fn digest(e: &Expanded) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut take = |b: u8| h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        for p in &e.pieces {
            p.prefab.bytes().for_each(&mut take);
            for v in p.matrix.m.iter().flatten() {
                v.to_bits().to_le_bytes().into_iter().for_each(&mut take);
            }
        }
        for j in &e.joints {
            for v in [j.at.x, j.at.y, j.at.z, j.turn, j.gap] {
                v.to_bits().to_le_bytes().into_iter().for_each(&mut take);
            }
        }
        h
    }

    #[test]
    fn the_same_path_and_seed_give_the_same_pieces() {
        let r = run(&["a", "b", "c"]);
        let points = curve();
        let a = expand(&input(&points, &r, 7));
        assert_eq!(a, expand(&input(&points, &r, 7)));
        // The same on every run, host and build.
        assert_eq!(digest(&a), 0x6c1efb202ff7b697);
        assert_ne!(a.pieces, expand(&input(&points, &r, 8)).pieces);
    }

    #[test]
    fn a_sharp_bend_is_said_and_the_corner_stays_closed() {
        let r = run(&["a", "b"]);
        let points = [
            Vec3::ZERO,
            Vec3::new(9.0, 0.0, 0.0),
            Vec3::new(9.0, 0.0, 9.0),
        ];
        let mut i = input(&points, &r, 1);
        i.shape = PathShape::Straight;
        let e = expand(&i);
        assert_eq!(segments(&e).len(), 6);
        let said: Vec<&String> = e.problems.iter().filter(|p| p.contains("bend")).collect();
        assert_eq!(said.len(), 1, "{:?}", e.problems);
        assert!(
            said[0].contains("90 degrees at (9.0, 0.0, 0.0)"),
            "{said:?}"
        );
        assert!(
            e.joints.iter().all(|j| j.gap <= r.max_gap),
            "{:?}",
            e.joints
        );
    }

    #[test]
    fn a_bend_just_under_max_turn_passes_and_just_over_does_not() {
        // The shipped `garden_wall`: 0.4 m segments, a 0.54 m cap, 12 degrees.
        let r = run(&["a", "b"]);
        let bent = |degrees: f32| {
            let a = degrees.to_radians();
            let (s, c) = (trino_core::math3d::sin(a), trino_core::math3d::cos(a));
            let points = [
                Vec3::ZERO,
                Vec3::new(6.0, 0.0, 0.0),
                Vec3::new(6.0 + 6.0 * c, 0.0, 6.0 * s),
            ];
            let mut i = input(&points, &r, 1);
            i.shape = PathShape::Straight;
            (i.depth, i.cap_depth) = (0.4, 0.54);
            expand(&i)
        };
        let under = bent(11.8);
        assert!(under.problems.is_empty(), "{:?}", under.problems);
        assert!(under.joints.iter().any(|j| j.turn > 11.0), "{under:?}");
        let over = bent(13.0).problems;
        assert!(
            over.iter().any(|p| p.contains("needs a corner part")),
            "{over:?}"
        );
    }

    #[test]
    fn a_cap_much_wider_than_its_segment_stays_closed_at_a_bend() {
        // Reaching past the joint by the segment's depth, a 1.4 m cap over
        // 0.4 m would open 10 cm on the outside of an 11.8 degree bend.
        let r = run(&["a", "b"]);
        let a = 11.8f32.to_radians();
        let (s, c) = (trino_core::math3d::sin(a), trino_core::math3d::cos(a));
        let points = [
            Vec3::ZERO,
            Vec3::new(6.0, 0.0, 0.0),
            Vec3::new(6.0 + 6.0 * c, 0.0, 6.0 * s),
        ];
        let mut i = input(&points, &r, 1);
        i.shape = PathShape::Straight;
        (i.depth, i.cap_depth) = (0.4, 1.4);
        let e = expand(&i);
        let caps: Vec<&Piece> = (e.pieces.iter())
            .filter(|p| p.kind == PieceKind::Cap)
            .collect();
        assert_eq!(caps.len(), 4);
        for w in caps.windows(2) {
            let along = |p: &Piece| flat(Vec3::new(p.matrix.m[0][0], 0.0, p.matrix.m[2][0]));
            let bisector = (along(w[0]).normalized() + along(w[1]).normalized()).normalized();
            for side in [0.7, -0.7] {
                let end = w[0].matrix.transform_point(Vec3::new(1.5, 0.0, side));
                let start = w[1].matrix.transform_point(Vec3::new(-1.5, 0.0, side));
                let open = flat(start - end).dot(bisector);
                assert!(open < 0.005, "{open} at side {side}");
            }
        }
    }

    #[test]
    fn steps_are_level_and_follow_the_ground() {
        let r = run(&["a"]);
        let points = [Vec3::ZERO, Vec3::new(12.0, 0.0, 0.0)];
        // A 20% slope the path knows nothing of.
        let ground = |p: Vec3| Some(p.x * 0.2);
        let mut i = input(&points, &r, 1);
        i.shape = PathShape::Straight;
        i.follow = Follow::Step;
        i.ground = Some(&ground);
        let e = expand(&i);
        let floors: Vec<f32> = segments(&e).iter().map(|p| p.matrix.m[1][3]).collect();
        assert_eq!(floors.len(), 4);
        for (k, y) in floors.iter().enumerate() {
            assert!((y - k as f32 * 0.6).abs() < 1e-3, "{floors:?}");
            assert_eq!(segments(&e)[k].matrix.m[1][0], 0.0, "level");
        }
        // By slope: sheared, the floor on the ground at both ends, ends vertical.
        i.follow = Follow::Slope;
        let e = expand(&i);
        let m = segments(&e)[1].matrix;
        let a = m.transform_point(Vec3::new(-1.5, 0.0, 0.0));
        let top = m.transform_point(Vec3::new(-1.5, 3.0, 0.0));
        assert!(
            (a.y - 0.6).abs() < 1e-3 && (a.x - 3.0).abs() < 1e-3,
            "{a:?}"
        );
        assert_eq!((top.x, top.z), (a.x, a.z));
    }

    #[test]
    fn a_doubled_point_is_a_corner_on_either_shape() {
        let r = run(&["a", "b"]);
        let corner = Vec3::new(9.0, 0.0, 0.0);
        let points = [Vec3::ZERO, corner, corner, Vec3::new(9.0, 0.0, 9.0)];
        for shape in [PathShape::Straight, PathShape::Smooth] {
            let mut i = input(&points, &r, 1);
            i.shape = shape;
            let e = expand(&i);
            // A segment ends on the corner (past it by the half depth that
            // closes the turn): the wall does not cut across.
            let reached = segments(&e).iter().any(|p| {
                let end = p.matrix.transform_point(Vec3::new(1.5, 0.0, 0.0));
                size(end - corner) < 0.25 + 1e-3
            });
            assert!(reached, "{shape:?}: {:?}", e.joints);
        }
    }

    #[test]
    fn a_path_no_wall_can_be_made_of_is_refused() {
        let r = run(&["a"]);
        let ends = [Vec3::ZERO, Vec3::new(40.0, 0.0, 0.0)];
        let mut short = input(&ends, &r, 1);
        short.length = 0.0001;
        let points = [Vec3::ZERO, Vec3::new(f32::NAN, 0.0, 0.0)];
        let far = [Vec3::ZERO, Vec3::new(1.0e30, 0.0, 0.0)];
        for (i, said) in [
            (short, "limit of 1024 segments"),
            (input(&points, &r, 1), "not a number"),
            (input(&far, &r, 1), "or is too far"),
        ] {
            let e = expand(&i);
            assert!(e.pieces.is_empty());
            assert!(
                e.problems
                    .iter()
                    .any(|p| p.contains(said) && p.contains("`wall`")),
                "{said}: {:?}",
                e.problems
            );
        }
    }

    #[test]
    fn a_length_that_does_not_divide_is_said() {
        let r = run(&["a"]);
        let points = [Vec3::ZERO, Vec3::new(4.4, 0.0, 0.0)];
        let mut i = input(&points, &r, 1);
        i.shape = PathShape::Straight;
        let e = expand(&i);
        assert!(
            e.problems.iter().any(|p| p.contains("stretch")),
            "{:?}",
            e.problems
        );
    }
}
