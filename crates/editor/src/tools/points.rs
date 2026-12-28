//! The points of a path in the world: its line, the place on it that is under
//! the mouse, and a point moved, put in or taken out (issue #338, ADR 0108).
//! The Scene view draws this line, the Inspector measures it and the Shape
//! tool ([`super::knobs`]) changes its points.
//!
//! The points are the file's numbers, in the units of their space; what
//! moves them, its steps and its grid are the world's metres. A point that is
//! not changed keeps its bits.

use eframe::egui::Pos2;
use trino_core::path::{Path, PathPoints, PathShape};
use trino_core::{Mat34, Vec3};

use super::snap::Snap;
use super::turn;
use super::volume::{Form, Limits, Part, Volume};
use crate::gizmo::Proj;

/// The lines a smooth segment is drawn with.
pub const CURVE_LINES: usize = 16;
/// How near its line the mouse is on it: what grabs a dot.
const LINE_PX: f32 = super::handle::GRAB_PX;
/// A place of the grid is an end of a segment as near to it as this much of a
/// step.
const ON_END: f32 = 0.01;

/// Points in the world.
pub struct Placed(Vec<Vec3>);

impl PathPoints for Placed {
    fn count(&self) -> usize {
        self.0.len()
    }
    fn get(&self, i: usize) -> Vec3 {
        self.0[i]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Points {
    pub points: Vec<[f32; 3]>,
    pub shape: PathShape,
    pub closed: bool,
    /// The space they are in: it begins at the gizmo's offset.
    pub space: Mat34,
}

/// A place on the line of a path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OnLine {
    pub segment: usize,
    pub at: Vec3,
    /// How far from the mouse it is, on the screen.
    pub px: f32,
}

impl Points {
    /// It in the world, as a game walks it (ADR 0108). (The points are placed
    /// and not the curve: under a scale that is not even the two are
    /// different curves.)
    pub fn path(&self) -> Path<Placed> {
        let placed = (0..self.points.len()).map(|i| self.at(i)).collect();
        Path::new(Placed(placed), self.shape, self.closed)
    }

    /// The line it is drawn as, segment by segment: which one, and the ends
    /// of a piece with the `t` they are at.
    pub fn line(path: &Path<Placed>) -> impl Iterator<Item = (usize, [(f32, Vec3); 2])> {
        let steps = match path.shape {
            PathShape::Straight => 1,
            PathShape::Smooth => CURVE_LINES,
        };
        let all = (0..path.segments()).filter_map(|i| Some((i, path.segment(i)?)));
        all.flat_map(move |(i, segment)| {
            let at = move |k: usize| {
                let t = k as f32 / steps as f32;
                (t, segment.point(t))
            };
            (0..steps).map(move |k| (i, [at(k), at(k + 1)]))
        })
    }

    /// Numbers as a place in its space.
    fn place(&self, center: [f32; 3]) -> Volume {
        Volume {
            form: Form::Place,
            center,
            frame: self.space,
        }
    }

    /// Where the point `i` is in the world.
    pub fn at(&self, i: usize) -> Vec3 {
        self.place(self.points[i]).at(Part::Center)
    }

    /// The numbers of the point `i` taken to `to`, each held to `limits`.
    fn taken(&self, i: usize, to: Vec3, snap: &Snap, limits: (f32, f32)) -> [f32; 3] {
        let limits = Limits {
            size: limits,
            center: limits,
        };
        let v = self.place(self.points[i]);
        v.dragged(Part::Center, to, snap, false, &limits).center
    }

    /// It with the point `i` taken to `to`, in steps or on the grid.
    pub fn moved(&self, i: usize, to: Vec3, snap: &Snap, limits: (f32, f32)) -> Points {
        let mut out = self.clone();
        out.points[i] = self.taken(i, to, snap, limits);
        out
    }

    /// The place on its line that is under the mouse.
    pub fn under(&self, proj: &Proj, mouse: Pos2) -> Option<OnLine> {
        let path = self.path();
        let far = |at: Vec3| proj.project(at).map_or(f32::MAX, |p| (p - mouse).length());
        let mut best = (LINE_PX, None);
        for (segment, [(from, a), (to, b)]) in Self::line(&path) {
            // (A piece that is behind the eye at one end is not drawn.)
            let (Some(p), Some(q)) = (proj.project(a), proj.project(b)) else {
                continue;
            };
            let way = q - p;
            let along = (mouse - p).dot(way) / way.length_sq().max(1e-12);
            let px = (p + way * along.clamp(0.0, 1.0) - mouse).length();
            if px < best.0 {
                best = (px, Some((segment, from, to)));
            }
        }
        let (px, found) = best;
        let (i, mut from, mut to) = found?;
        let segment = path.segment(i)?;
        // (Half way on the screen is not half way in the world.)
        for _ in 0..48 {
            let third = (to - from) / 3.0;
            let [a, b] = [from + third, to - third].map(|t| segment.point(t));
            if far(a) <= far(b) {
                to -= third;
            } else {
                from += third;
            }
        }
        let at = segment.point((from + to) * 0.5);
        Some(OnLine { segment: i, at, px })
    }

    /// It with a new point at a place on its line, and which one that is.
    /// Steps say how far a drag goes, and there is none yet; the grid is a
    /// place, and the new point is on it, in the ways its segment goes,
    /// unless that is where one of the segment's ends is. `None` in a space
    /// that is flat, where no numbers mean that place.
    pub fn with(&self, on: &OnLine, snap: &Snap, limits: (f32, f32)) -> Option<(Points, usize)> {
        turn::inverse(&turn::linear(&self.space))?;
        let (from, new) = (on.segment, on.segment + 1);
        let ends = [from, new % self.points.len()].map(|i| self.at(i));
        // (An end that was typed or computed is not on the grid to the bit.)
        let free = |at: &[f32; 3]| {
            let at = self.place(*at).at(Part::Center);
            let far = ends.map(|end| turn::len(turn::between(at, end)));
            far.iter()
                .all(|d| *d > f64::from(snap.steps.length * ON_END))
        };
        let on_grid = snap.on && snap.steps.grid;
        let on_grid = on_grid.then(|| self.taken(from, on.at, snap, limits));
        let at = on_grid
            .filter(free)
            .unwrap_or_else(|| self.taken(from, on.at, &Snap::default(), limits));
        let mut out = self.clone();
        out.points.insert(new, at);
        Some((out, new))
    }

    /// It without the point `i`.
    pub fn without(&self, i: usize) -> Points {
        let mut out = self.clone();
        out.points.remove(i);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::snap::Steps;
    use super::super::tests::view;
    use super::super::volume::AXES;
    use super::*;
    use eframe::egui::Vec2;
    use trino_scene::Transform;

    const ANY: (f32, f32) = (f32::MIN, f32::MAX);

    fn near(a: Vec3, b: Vec3, by: f32) -> bool {
        let d = a - b;
        d.dot(d).sqrt() < by
    }

    fn grid(length: f32, grid: bool) -> Snap {
        let steps = Steps {
            length,
            grid,
            ..Steps::default()
        };
        Snap { on: true, steps }
    }

    /// A bent row of points, in a space that turns, mirrors and stretches.
    fn bent(shape: PathShape, closed: bool) -> Points {
        let t = Transform {
            pos: [0.5, 0.25, -0.5],
            rot: [10.0, 35.0, 5.0],
            scale: [-1.5, 1.0, 0.8],
            ..Transform::default()
        };
        Points {
            points: vec![
                [-2.0, 0.0, 0.0],
                [-0.5, 0.4, 1.2],
                [1.0, 0.0, 0.123_456_7],
                [2.0, 1.0, -1.5],
            ],
            shape,
            closed,
            space: t.matrix(),
        }
    }

    fn all() -> [Points; 4] {
        use PathShape::{Smooth, Straight};
        [
            bent(Straight, false),
            bent(Straight, true),
            bent(Smooth, false),
            bent(Smooth, true),
        ]
    }

    fn views() -> [Proj; 3] {
        let at = Vec3::new(0.0, 0.5, 0.0);
        [
            view(Vec3::new(3.0, 5.0, -9.0), at),
            view(Vec3::new(-8.0, 2.0, -4.0), at),
            view(Vec3::new(1.0, 12.0, 0.5), at),
        ]
    }

    /// The place under the mouse is on the line, of the segment that is
    /// there, the nearest to it on the screen and not in the world; off the
    /// line there is none.
    #[test]
    fn a_place_on_the_line_is_the_one_under_the_mouse() {
        let mut seen = 0;
        for p in all() {
            let path = p.path();
            for proj in views() {
                for segment in 0..path.segments() {
                    for t in [0.2, 0.5, 0.8] {
                        let at = path.point(segment, t).unwrap();
                        let px = proj.project(at).unwrap();
                        let on = p.under(&proj, px).unwrap();
                        let is = proj.project(on.at).unwrap();
                        assert!((is - px).length() < 0.1, "{is:?} {px:?}");
                        // (Two of its segments may cross on the screen.)
                        if on.segment != segment {
                            continue;
                        }
                        seen += 1;
                        assert!(near(on.at, at, 0.02), "{segment} {t}: {:?} {at:?}", on.at);
                        // Beside it: straight across from the mouse.
                        let next = path.point(segment, t + 0.01).unwrap();
                        let way = (proj.project(next).unwrap() - px).normalized();
                        let across = Vec2::new(-way.y, way.x);
                        let on = p.under(&proj, px + across * 5.0).unwrap();
                        assert!(on.px < 5.1, "{}", on.px);
                        if on.segment != segment {
                            continue;
                        }
                        let is = proj.project(on.at).unwrap();
                        assert!((is - px).length() < 1.5, "{is:?} {px:?}");
                    }
                }
                let away = proj.project(p.at(0)).unwrap() + Vec2::new(-300.0, 200.0);
                assert_eq!(p.under(&proj, away), None);
            }
        }
        assert!(seen > 100, "{seen}");
        // A segment that begins behind the eye is not drawn; the next one is.
        let p = Points {
            points: vec![[6.0, 9.5, -18.0], [-2.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
            space: Mat34::IDENTITY,
            ..bent(PathShape::Straight, false)
        };
        let [first, next] = [0, 1].map(|s| p.path().point(s, 0.9).unwrap());
        assert!(views()[0].project(p.at(0)).is_none());
        assert_eq!(
            p.under(&views()[0], views()[0].project(first).unwrap()),
            None
        );
        let on = p.under(&views()[0], views()[0].project(next).unwrap());
        assert_eq!(on.unwrap().segment, 1);
        // Nothing is between less than two points.
        for n in 0..2 {
            let mut p = bent(PathShape::Straight, true);
            p.points.truncate(n);
            let mouse = views()[0].project(bent(PathShape::Straight, true).at(0));
            assert_eq!(p.under(&views()[0], mouse.unwrap()), None);
        }
    }

    /// A new point comes after the one its segment begins at, on the line;
    /// the others keep their bits, and a straight path its length.
    #[test]
    fn a_new_point_is_on_its_segment() {
        for p in all() {
            let path = p.path();
            for segment in 0..path.segments() {
                let at = path.point(segment, 0.3).unwrap();
                let on = OnLine {
                    segment,
                    at,
                    px: 0.0,
                };
                // (A step is not a place: it moves nothing here.)
                let (now, new) = p.with(&on, &grid(0.5, false), ANY).unwrap();
                assert_eq!(new, segment + 1);
                assert!(near(now.at(new), at, 5e-5), "{:?} {at:?}", now.at(new));
                assert_eq!(now.without(new), p);
                if p.shape == PathShape::Straight {
                    let (a, b) = (now.path().length(), path.length());
                    assert!((a - b).abs() < 2e-4, "{a} {b}");
                }
            }
        }
        // From the last point of a closed one to its first: at the end.
        let p = bent(PathShape::Straight, true);
        let at = p.path().point(3, 0.5).unwrap();
        let on = OnLine {
            segment: 3,
            at,
            px: 0.0,
        };
        assert_eq!(p.with(&on, &Snap::default(), ANY).unwrap().1, 4);
        // A curve may go past the limits its points are held to.
        let at = p.path().point(0, 0.9).unwrap();
        let far = OnLine {
            segment: 0,
            at,
            px: 0.0,
        };
        let (now, _) = p.with(&far, &Snap::default(), (-9.0, 0.25)).unwrap();
        assert_eq!(now.points[1][1..], [0.25; 2]);
        // A flat space has no numbers for it.
        let mut flat = p;
        for row in &mut flat.space.m {
            row[1] = 0.0;
        }
        assert_eq!(flat.with(&on, &Snap::default(), ANY), None);
    }

    /// On the grid a new point is on it at once, in the ways its segment
    /// goes; where that is an end of its segment it is on the line.
    #[test]
    fn a_new_point_is_on_the_grid() {
        let p = Points {
            points: vec![[0.0, 0.3, 0.0], [4.0, 0.3, 2.0], [4.2, 0.3, 2.0]],
            shape: PathShape::Straight,
            closed: false,
            space: Transform {
                pos: [0.25, 0.0, 0.0],
                ..Transform::default()
            }
            .matrix(),
        };
        let with = |segment: usize, t: f32, snap: &Snap| {
            let at = p.path().point(segment, t).unwrap();
            let on = OnLine {
                segment,
                at,
                px: 0.0,
            };
            let (now, new) = p.with(&on, snap, ANY).unwrap();
            now.at(new)
        };
        let at = with(0, 0.3, &grid(1.0, true));
        assert!(near(at, Vec3::new(1.0, 0.3, 1.0), 1e-5), "{at:?}");
        let off = Snap {
            on: false,
            ..grid(1.0, true)
        };
        let at = with(0, 0.3, &off);
        assert!(near(at, Vec3::new(1.45, 0.3, 0.6), 1e-5), "{at:?}");
        // (The place of the grid nearest to 4.43 is the segment's end, 4.45.)
        let at = with(1, 0.9, &grid(0.89, true));
        assert!(near(at, Vec3::new(4.43, 0.3, 2.0), 1e-5), "{at:?}");
        // (And to 4.27 its beginning, 4.25.)
        let at = with(1, 0.1, &grid(0.85, true));
        assert!(near(at, Vec3::new(4.27, 0.3, 2.0), 1e-5), "{at:?}");
        // An end that is on the grid but for its last digits is an end too; one
        // some way off it, for the step it has, leaves the place to the new
        // point. (In the world's meters, whatever scale the points are under.)
        for (scale, step, end, t, want) in [
            (1.0, 1.0, 1.000_001, 0.95, 0.95),
            (1.0, 1.0, 1.02, 0.95, 1.0),
            (1.0, 0.1, 1.005, 0.97, 1.0),
            (10.0, 1.0, 1.02, 0.95, 1.0),
        ] {
            let p = Points {
                points: vec![[-3.0 / scale, 0.0, 0.0], [0.0; 3], [end / scale, 0.0, 0.0]],
                space: Mat34::from_rotation_scale_translation(
                    Vec3::ZERO,
                    Vec3::new(scale, scale, scale),
                    Vec3::ZERO,
                ),
                ..p.clone()
            };
            let on = OnLine {
                segment: 1,
                at: p.path().point(1, t).unwrap(),
                px: 0.0,
            };
            let (now, new) = p.with(&on, &grid(step, true), ANY).unwrap();
            let x = now.at(new).x;
            assert!((x - want).abs() < 1e-4, "{scale}, {step}, {end}: {x}");
        }
    }

    /// A point goes where it is taken: by steps along the axes of its space,
    /// or onto the world's grid, held to its limits. The others, and what of
    /// it does not go, keep their bits.
    #[test]
    fn a_moved_point_moves_alone() {
        for p in all() {
            for i in 0..4 {
                let to = p.at(i) + Vec3::new(0.31, -0.22, 0.47);
                let now = p.moved(i, to, &Snap::default(), ANY);
                assert!(near(now.at(i), to, 5e-5), "{:?} {to:?}", now.at(i));
                let mut back = now;
                back.points[i] = p.points[i];
                assert_eq!(back, p);
            }
        }
        // A step is the world's half metre, along its own X, and what does not
        // go keeps its bits.
        let p = bent(PathShape::Straight, false);
        let x = p.space.transform_point(AXES[0]) - p.space.transform_point(Vec3::ZERO);
        let now = p.moved(2, p.at(2) + x * 0.36, &grid(0.5, false), ANY);
        let gone = now.at(2) - p.at(2);
        assert!((gone.dot(gone).sqrt() - 0.5).abs() < 1e-4, "{now:?}");
        assert!(now.points[2][0] > 1.3, "{now:?}");
        assert_eq!(now.points[2][1..], [0.0, 0.123_456_7]);
        let now = p.moved(1, Vec3::new(0.6, 1.1, 0.9), &grid(0.5, true), ANY);
        assert!(near(now.at(1), Vec3::new(0.5, 1.0, 1.0), 1e-4), "{now:?}");
        let now = p.moved(0, p.at(0) + x * 9.0, &Snap::default(), (-9.0, 3.0));
        assert_eq!(now.points[0][0], 3.0);
    }
}
