//! Paths through points: a patrol's round, a rail, a camera's track (issue
//! #338, ADR 0108).
//!
//! A [`Path`] goes through its points in order, straight or on a smooth
//! curve, open or back to the first one. It borrows them, from a `const` or
//! from an entity's data in a baked scene
//! ([`Props::get_list`](crate::props::Props::get_list)), and the editor draws
//! the same functions a game asks:
//!
//! ```
//! use trino_core::{Vec3, path::{Path, PathShape}};
//!
//! const ROUND: [Vec3; 3] =
//!     [Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 3.0)];
//! let path = Path::new(&ROUND[..], PathShape::Straight, false);
//! assert_eq!(path.segments(), 2);
//! // Three and a half meters along it, and where it is heading there.
//! let at = path.at_distance(3.5).unwrap();
//! assert!((at.position.x - 3.5).abs() < 1e-4 && at.direction.x > 0.99);
//! ```
//!
//! **The smooth curve** is the centripetal Catmull-Rom spline: it goes through
//! every point, a point moves only the two segments on each side of it, and
//! it has no loop or cusp between two points however uneven they are. An open
//! one begins and ends as if the path went on straight.
//!
//! **A corner in a smooth path** is a point written twice: the curve comes to it
//! heading straight from the point before, and leaves straight for the next
//! one. Between the two is a segment of length zero, which a distance along
//! the path goes over at once.
//!
//! **In which space.** Turning, moving and scaling the points evenly gives the
//! same path turned, moved and scaled. A scale that is not even does not: use
//! the points where the path is meant.
//!
//! **How far.** Points are less than 1e18 m from each other: the square of much
//! more is past what an `f32` holds, and lengths and curves are then not
//! numbers.
//!
//! **Determinism.** Only `+ - * /`, comparisons and the core's
//! [`sqrt`](crate::math3d::sqrt): the same bits on every target.
//!
//! **Cost.** [`Path::point`] of a smooth segment takes six square roots.
//! Many places on one are cheaper from its [`Path::segment`].
//! [`Path::length`] takes 26 for each smooth segment and one for a straight
//! one, and [`Path::at_distance`] measures every segment before the place, then
//! about 80 more to find it in a smooth one. What moves along a path every
//! frame on a console keeps the lengths of its segments, or a segment and its `t`.

use crate::Vec3;
use crate::math3d::sqrt;
use crate::props::PropList;

/// Something a [`Path`] goes through: points in order.
pub trait PathPoints {
    fn count(&self) -> usize;
    /// Point `i`, below [`count`](Self::count).
    fn get(&self, i: usize) -> Vec3;
}

impl PathPoints for [Vec3] {
    fn count(&self) -> usize {
        self.len()
    }
    fn get(&self, i: usize) -> Vec3 {
        self[i]
    }
}

/// A `Vec3s` of an entity's data. A list of another type has no points.
impl PathPoints for PropList<'_> {
    fn count(&self) -> usize {
        // (One look: every element of a list has its type.)
        self.vec3(0).map_or(0, |_| self.len())
    }
    fn get(&self, i: usize) -> Vec3 {
        self.vec3(i).unwrap_or(Vec3::ZERO)
    }
}

impl<P: PathPoints + ?Sized> PathPoints for &P {
    fn count(&self) -> usize {
        (**self).count()
    }
    fn get(&self, i: usize) -> Vec3 {
        (**self).get(i)
    }
}

/// How a [`Path`] goes from one point to the next.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PathShape {
    #[default]
    Straight,
    /// Centripetal Catmull-Rom.
    Smooth,
}

/// A path through points. See the [module](self).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Path<P> {
    pub points: P,
    pub shape: PathShape,
    /// It goes on from the last point to the first.
    pub closed: bool,
}

/// A place on a path.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PathAt {
    pub position: Vec3,
    /// Where it is heading, length 1; zero on a segment of length zero.
    pub direction: Vec3,
    /// The segment, from point `segment` to the next one.
    pub segment: usize,
    /// How far into the segment, 0 to 1. Even steps of it are even steps of
    /// the way only on a straight one.
    pub t: f32,
}

/// A smooth segment is measured in this many pieces.
const PIECES: usize = 4;

/// How many times [`Path::at_distance`] halves the piece of a smooth segment
/// the distance ends in: to a 16,384th of the segment.
const STEPS: u32 = 12;

/// Gauss-Legendre, five samples over -1 to 1: where, and how much each counts.
const GAUSS: [(f32, f32); 5] = [
    (-0.906_179_85, 0.236_926_89),
    (-0.538_469_3, 0.478_628_67),
    (0.0, 0.568_888_9),
    (0.538_469_3, 0.478_628_67),
    (0.906_179_85, 0.236_926_89),
];

/// A segment as a cubic: `d + c t + b t^2 + a t^3`.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Cubic {
    a: Vec3,
    b: Vec3,
    c: Vec3,
    d: Vec3,
}

impl Cubic {
    fn point(&self, t: f32) -> Vec3 {
        ((self.a * t + self.b) * t + self.c) * t + self.d
    }

    /// The way per unit of `t`.
    fn slope(&self, t: f32) -> Vec3 {
        (self.a * (3.0 * t) + self.b * 2.0) * t + self.c
    }

    fn piece(&self, i: usize) -> f32 {
        let at = |i: usize| i as f32 / PIECES as f32;
        self.length(at(i), at(i + 1))
    }

    /// The length from `t0` to `t1`.
    fn length(&self, t0: f32, t1: f32) -> f32 {
        let (half, mid) = ((t1 - t0) * 0.5, (t1 + t0) * 0.5);
        let mut sum = 0.0;
        for (x, w) in GAUSS {
            sum += w * length(self.slope(mid + half * x));
        }
        sum * half
    }
}

fn length(v: Vec3) -> f32 {
    sqrt(v.dot(v))
}

/// The way from one point of a path to the next: [`Path::segment`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Segment {
    from: Vec3,
    to: Vec3,
    /// Of a smooth one.
    curve: Option<Cubic>,
}

impl Segment {
    /// Where it is `t` (held to 0..1) into it.
    pub fn point(&self, t: f32) -> Vec3 {
        let (from, to) = (self.from, self.to);
        let t = crate::scalar::clamp01(t);
        // Its points are its points, to the bit.
        if t == 0.0 {
            return from;
        }
        if t == 1.0 {
            return to;
        }
        match &self.curve {
            None => from + (to - from) * t,
            Some(curve) => curve.point(t),
        }
    }

    /// Where it is heading there, length 1; zero where its ends are one place.
    pub fn direction(&self, t: f32) -> Vec3 {
        let t = crate::scalar::clamp01(t);
        let straight = (self.to - self.from).normalized();
        let Some(curve) = &self.curve else {
            return straight;
        };
        // (Where the curve turns back on itself it stops for an instant.)
        let slope = curve.slope(t).normalized();
        if slope == Vec3::ZERO { straight } else { slope }
    }

    pub fn length(&self) -> f32 {
        match &self.curve {
            None => length(self.to - self.from),
            Some(curve) => (0..PIECES).map(|i| curve.piece(i)).sum(),
        }
    }

    /// The `t` that is `left` into it, `len` being its length.
    fn t_at(&self, left: f32, len: f32) -> f32 {
        if left <= 0.0 {
            return 0.0;
        }
        if left >= len {
            return 1.0;
        }
        let Some(curve) = &self.curve else {
            return left / len;
        };
        // The same pieces the length is the sum of, then halves of one.
        let (mut piece, mut left) = (0, left);
        while piece + 1 < PIECES {
            let len = curve.piece(piece);
            if left < len {
                break;
            }
            left -= len;
            piece += 1;
        }
        let mut step = 0.5 / PIECES as f32;
        let mut t = piece as f32 / PIECES as f32;
        for _ in 0..STEPS {
            let half = curve.length(t, t + step);
            if left >= half {
                left -= half;
                t += step;
            }
            step *= 0.5;
        }
        // What is left of the last stretch, as if it were straight.
        let rest = curve.length(t, t + step * 2.0);
        if rest > 0.0 {
            t += step * 2.0 * crate::scalar::clamp01(left / rest);
        }
        crate::scalar::clamp01(t)
    }
}

impl<P: PathPoints> Path<P> {
    pub const fn new(points: P, shape: PathShape, closed: bool) -> Self {
        Path {
            points,
            shape,
            closed,
        }
    }

    /// How many segments it has: one less than its points, or as many when it
    /// is closed. A closed path of two points goes there and back.
    pub fn segments(&self) -> usize {
        match (self.points.count(), self.closed) {
            (0 | 1, _) => 0,
            (n, true) => n,
            (n, false) => n - 1,
        }
    }

    /// A segment, to ask for many places on it: what a smooth one takes to
    /// work out is worked out once. `None` past the last segment.
    pub fn segment(&self, segment: usize) -> Option<Segment> {
        let (from, to) = self.ends(segment)?;
        let curve = match self.shape {
            PathShape::Straight => None,
            PathShape::Smooth => Some(self.cubic(segment, from, to)),
        };
        Some(Segment { from, to, curve })
    }

    /// Where it is `t` (held to 0..1) into a segment. `None` past the last segment.
    pub fn point(&self, segment: usize, t: f32) -> Option<Vec3> {
        Some(self.segment(segment)?.point(t))
    }

    /// Where it is heading `t` into a segment, length 1; zero where the two
    /// ends of the segment are one place.
    pub fn direction(&self, segment: usize, t: f32) -> Option<Vec3> {
        Some(self.segment(segment)?.direction(t))
    }

    /// The length of a segment, 0 past the last one.
    pub fn segment_length(&self, segment: usize) -> f32 {
        self.segment(segment).map_or(0.0, |s| s.length())
    }

    /// The length of the whole path.
    pub fn length(&self) -> f32 {
        (0..self.segments()).map(|s| self.segment_length(s)).sum()
    }

    /// The place `distance` along it from its first point: its ends before 0
    /// and past its length (a closed path is not gone round again:
    /// [`repeat`](crate::scalar::repeat) the distance over the length for
    /// that). `None` for a path without a point.
    pub fn at_distance(&self, distance: f32) -> Option<PathAt> {
        let count = self.segments();
        if count == 0 {
            return (self.points.count() > 0).then(|| PathAt {
                position: self.points.get(0),
                direction: Vec3::ZERO,
                segment: 0,
                t: 0.0,
            });
        }
        // (A NaN is no way along it.)
        let mut left = if distance > 0.0 { distance } else { 0.0 };
        for segment in 0..count {
            let s = self.segment(segment)?;
            let len = s.length();
            if left > len && segment + 1 < count {
                left -= len;
                continue;
            }
            let t = s.t_at(left, len);
            return Some(PathAt {
                position: s.point(t),
                direction: s.direction(t),
                segment,
                t,
            });
        }
        None
    }

    fn ends(&self, segment: usize) -> Option<(Vec3, Vec3)> {
        if segment >= self.segments() {
            return None;
        }
        let next = if segment + 1 == self.points.count() {
            0
        } else {
            segment + 1
        };
        Some((self.points.get(segment), self.points.get(next)))
    }

    /// The smooth segment between `p1` and `p2`: the cubic with the tangents
    /// of the centripetal Catmull-Rom spline.
    fn cubic(&self, segment: usize, p1: Vec3, p2: Vec3) -> Cubic {
        let n = self.points.count();
        let way = p2 - p1;
        // The points beside the segment; at an open end, straight on.
        let p0 = match segment {
            0 if self.closed => self.points.get(n - 1),
            0 => p1 - way,
            s => self.points.get(s - 1),
        };
        let p3 = match segment + 2 {
            i if i < n => self.points.get(i),
            i if self.closed => self.points.get(i - n),
            _ => p2 + way,
        };
        // Knots a square root of the distance apart.
        let knot = |a: Vec3, b: Vec3| sqrt(length(b - a));
        let dt = knot(p1, p2);
        if dt <= 0.0 {
            return Cubic {
                a: Vec3::ZERO,
                b: Vec3::ZERO,
                c: Vec3::ZERO,
                d: p1,
            };
        }
        // The tangent at the point between `a` and `c`, over this segment;
        // straight along it beside a point written twice, a corner.
        let tangent = |a: Vec3, b: Vec3, c: Vec3, before: f32, after: f32| {
            if before <= 0.0 || after <= 0.0 {
                return way;
            }
            let v = (b - a) * (1.0 / before) - (c - a) * (1.0 / (before + after))
                + (c - b) * (1.0 / after);
            v * dt
        };
        let m1 = tangent(p0, p1, p2, knot(p0, p1), dt);
        let m2 = tangent(p1, p2, p3, dt, knot(p2, p3));
        Cubic {
            a: (p1 - p2) * 2.0 + m1 + m2,
            b: way * 3.0 - m1 * 2.0 - m2,
            c: m1,
            d: p1,
        }
    }
}
