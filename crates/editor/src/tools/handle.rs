//! A point in the world held under the mouse: what every handle a tool draws
//! in the Scene view is dragged by. The transform gizmo's arrows, squares and
//! center go through it, and so can any other handle (a collider's face, a
//! light's radius, a point of a path): put a dot where it is
//! ([`draw_dot`], [`over_dot`]), hold it along what it may move on
//! ([`PointDrag::begin`]) and snap where the mouse takes it
//! ([`super::snap::Snap`]).
//!
//! ```ignore
//! // A radius: along a line from the center, in whole steps.
//! let held = PointDrag::begin(&proj, mouse, at, Along::Line(out))?;
//! let radius = snap.length((held.to(&proj, mouse)? - center).dot(out));
//! // A point on a path: on the ground's plane, on the grid.
//! let to = snap.position(at, held.to(&proj, mouse)?, &[X, Z]);
//! ```

use eframe::egui::{Color32, Painter, Pos2, Stroke};
use trino_core::Vec3;

use super::turn;
use crate::gizmo::Proj;

/// Screen radius of a dot, and of what grabs it.
pub const DOT_PX: f32 = 5.0;
pub const GRAB_PX: f32 = 8.0;

/// What a held point may move on. Unit vectors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Along {
    Line(Vec3),
    /// The plane with this normal.
    Plane(Vec3),
}

#[derive(Clone, Copy, Debug)]
pub struct PointDrag {
    /// Where the point was.
    pub at: Vec3,
    pub along: Along,
    /// From the point to what the mouse took hold of.
    grab: Vec3,
}

/// Along a line seen under less than this (its sine, 9 degrees) a pixel is a
/// long way: from the top a height is on such a line.
const END_ON: f32 = 0.15;

/// Within two degrees of a world axis (their cosine) a view is one along it:
/// the top and the bottom views stop short of the poles.
const AXIS_VIEW: f32 = 0.9994;

/// What goes with the mouse in every way it can: the plane square to the
/// view. In a view along an axis of the world it is square to that axis, so
/// what is along it keeps its bits.
pub fn screen(proj: &Proj) -> Along {
    let forward = proj.forward();
    let axis = super::volume::AXES
        .into_iter()
        .find(|a| a.dot(forward).abs() > AXIS_VIEW);
    Along::Plane(axis.unwrap_or(forward))
}

/// Can the mouse take a point at `at` along `along`? Not on a line seen end
/// on, or nearly so.
pub fn can_go(proj: &Proj, at: Vec3, along: Along) -> bool {
    match along {
        Along::Plane(_) => true,
        Along::Line(a) => {
            let across = turn::unit(at - proj.eye).cross(a);
            across.dot(across) > END_ON * END_ON
        }
    }
}

/// Past this many times the point's distance from the eye, the mouse is
/// close to the horizon and a pixel is kilometres.
const FAR: f32 = 100.0;

/// Where the mouse's ray meets what the point may move on: on a plane that
/// holds the line and faces the eye, for a line.
fn under(proj: &Proj, mouse: Pos2, at: Vec3, along: Along) -> Option<Vec3> {
    let eye = at - proj.eye;
    let normal = match along {
        Along::Plane(n) => n,
        Along::Line(a) => {
            let n = eye - a * eye.dot(a);
            // Seen end on, every point of it is under one pixel.
            if n.dot(n) < 1e-6 * eye.dot(eye) {
                return None;
            }
            turn::unit(n)
        }
    };
    let p = proj.plane_point(mouse, at, normal)?;
    let from = p - proj.eye;
    if from.dot(from) > FAR * FAR * eye.dot(eye) {
        return None;
    }
    Some(match along {
        // (Of the way there, nothing off the plane: from far away the sums
        // leave some.)
        Along::Plane(n) => at + ((p - at) - n * (p - at).dot(n)),
        Along::Line(a) => at + a * (p - at).dot(a),
    })
}

impl PointDrag {
    /// Hold the point `at` by what is under `mouse`. `None` where it could
    /// not follow: its line or plane seen edge on.
    pub fn begin(proj: &Proj, mouse: Pos2, at: Vec3, along: Along) -> Option<PointDrag> {
        let grab = under(proj, mouse, at, along)? - at;
        Some(PointDrag { at, along, grab })
    }

    /// Where the mouse takes it, not snapped. `None` past the horizon: it
    /// stays where it last was.
    pub fn to(&self, proj: &Proj, mouse: Pos2) -> Option<Vec3> {
        Some(under(proj, mouse, self.at, self.along)? - self.grab)
    }
}

/// Is `mouse` over the dot at `at`?
pub fn over_dot(proj: &Proj, at: Vec3, mouse: Pos2) -> bool {
    proj.project(at)
        .is_some_and(|p| (mouse - p).length() < GRAB_PX)
}

pub fn draw_dot(painter: &Painter, proj: &Proj, at: Vec3, color: Color32) {
    if let Some(p) = proj.project(at) {
        painter.circle(
            p,
            DOT_PX,
            color.gamma_multiply(0.3),
            Stroke::new(1.5, color),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::axis_views;
    use super::super::volume::AXES;
    use super::*;
    use eframe::egui::{Rect, Vec2};
    use trino_core::Camera3;

    fn proj(eye: Vec3, target: Vec3) -> Proj {
        let cam = Camera3 {
            eye,
            target,
            fov_y: 1.0,
            ..Camera3::DEFAULT
        };
        let rect = Rect::from_min_size(Pos2::new(30.0, 10.0), Vec2::new(640.0, 480.0));
        Proj::new(&cam, (640, 480), rect)
    }

    fn near(a: Vec3, b: Vec3, eps: f32) -> bool {
        let d = a - b;
        d.dot(d).sqrt() < eps
    }

    /// Held off its center, a point keeps under the pixel that took it:
    /// along a line in perspective, and on a plane.
    #[test]
    fn a_held_point_stays_under_the_mouse() {
        let p = proj(Vec3::new(6.0, 7.0, -8.0), Vec3::ZERO);
        let at = Vec3::new(1.0, 0.5, -1.0);
        let x = Vec3::new(1.0, 0.0, 0.0);
        let grab = x * 0.4;
        let mouse = p.project(at + grab).unwrap();
        let line = PointDrag::begin(&p, mouse, at, Along::Line(x)).unwrap();
        assert!(near(line.to(&p, mouse).unwrap(), at, 1e-3));
        for far in [2.0, -5.0] {
            let to = at + x * far;
            let got = line.to(&p, p.project(to + grab).unwrap()).unwrap();
            assert!(near(got, to, 0.01), "{far}: {got:?}");
        }
        // Off the line, the nearest of it: it never leaves it.
        let off = line.to(&p, mouse + Vec2::new(0.0, 60.0)).unwrap();
        assert!((off.y - at.y).abs() < 1e-5 && (off.z - at.z).abs() < 1e-5);

        let up = Vec3::new(0.0, 1.0, 0.0);
        let plane = PointDrag::begin(&p, mouse, at, Along::Plane(up)).unwrap();
        let to = at + Vec3::new(-2.0, 0.0, 1.5);
        let got = plane.to(&p, p.project(to + grab).unwrap()).unwrap();
        assert!(near(got, to, 0.01), "{got:?}");
    }

    #[test]
    fn nothing_moves_edge_on_or_past_the_horizon() {
        let z = Vec3::new(0.0, 0.0, 1.0);
        let p = proj(Vec3::new(0.0, 0.0, -8.0), Vec3::ZERO);
        let mid = p.project(Vec3::ZERO).unwrap();
        assert!(PointDrag::begin(&p, mid, Vec3::ZERO, Along::Line(z)).is_none());
        // Nor nearly end on, where a pixel is metres of it.
        let near = proj(Vec3::new(0.002, 0.0, -8.0), Vec3::new(0.002, 0.0, 0.0));
        let mid = near.project(Vec3::ZERO).unwrap();
        assert!(PointDrag::begin(&near, mid, Vec3::ZERO, Along::Line(z)).is_none());
        // The ground from two metres up: the sky is not on it, and just
        // under the horizon is kilometres away.
        let p = proj(Vec3::new(0.0, 2.0, -8.0), Vec3::new(0.0, 2.0, 0.0));
        let at = Vec3::ZERO;
        let up = Along::Plane(Vec3::new(0.0, 1.0, 0.0));
        let held = PointDrag::begin(&p, p.project(at).unwrap(), at, up).unwrap();
        let horizon = p.project(Vec3::new(0.0, 2.0, 100.0)).unwrap();
        assert!(held.to(&p, horizon - Vec2::new(0.0, 50.0)).is_none());
        assert!(held.to(&p, horizon + Vec2::new(0.0, 0.2)).is_none());
        assert!(held.to(&p, horizon + Vec2::new(0.0, 20.0)).is_some());
    }

    /// A line that is nearly a point on the screen takes no mouse along: a
    /// height from the top view, which is two degrees off it.
    #[test]
    fn a_line_seen_end_on_goes_nowhere() {
        let (x, y) = (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
        for (axis, p) in axis_views(Vec3::ZERO, 12.0) {
            for (k, a) in AXES.into_iter().enumerate() {
                let goes = can_go(&p, Vec3::ZERO, Along::Line(a));
                assert_eq!(goes, k != axis, "{k} from {axis}");
            }
            assert!(can_go(&p, Vec3::ZERO, screen(&p)));
        }
        let p = proj(Vec3::new(1.0, 0.0, -8.0), Vec3::ZERO);
        let z = Along::Line(x.cross(y));
        assert!(!can_go(&p, Vec3::ZERO, z), "7 degrees");
        assert!(can_go(&p, Vec3::new(-0.5, 0.0, 0.0), z), "11 degrees");
    }

    /// In a view along an axis of the world what goes with the mouse stays
    /// under it, and where it was along that axis to the bit.
    #[test]
    fn a_view_along_an_axis_moves_nothing_along_it() {
        let of = |v: Vec3| [v.x, v.y, v.z].map(f32::to_bits);
        for (axis, p) in axis_views(Vec3::ZERO, 40.0) {
            let along = screen(&p);
            assert_eq!(along, Along::Plane(AXES[axis]));
            for i in 1..60 {
                let at = Vec3::new(0.123_456_7, 0.345_678_9, -0.567_890_1) * (i as f32 * 0.37);
                let from = p.project(at).unwrap();
                let mouse = from + Vec2::new(3.0, 1.0);
                let held = PointDrag::begin(&p, mouse, at, along).unwrap();
                for by in [Vec2::new(120.0, 0.0), Vec2::new(-33.0, 71.0)] {
                    let to = held.to(&p, mouse + by).unwrap();
                    assert_eq!(of(to)[axis], of(at)[axis], "from {axis}: {to:?}");
                    let off = p.project(to).unwrap() - from - by;
                    assert!(off.length() < 0.5, "from {axis}: {off:?}");
                }
            }
        }
        let p = proj(Vec3::new(6.0, 7.0, -8.0), Vec3::ZERO);
        assert_eq!(screen(&p), Along::Plane(p.forward()), "any other view");
    }

    #[test]
    fn a_dot_is_grabbed_where_it_is_drawn() {
        let p = proj(Vec3::new(0.0, 0.0, -8.0), Vec3::ZERO);
        let at = Vec3::new(1.0, 1.0, 0.0);
        let px = p.project(at).unwrap();
        assert!(over_dot(&p, at, px + Vec2::new(5.0, 0.0)));
        assert!(!over_dot(&p, at, px + Vec2::new(12.0, 0.0)));
        assert!(!over_dot(&p, Vec3::new(0.0, 0.0, -20.0), px), "behind");
    }
}
