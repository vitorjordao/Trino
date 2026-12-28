//! The transform gizmo: what the Move, Rotate and Scale tools draw over the
//! selection, and which handle is under the mouse. What a drag on one does
//! is [`super::drag`]'s.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use trino_core::Vec3;

use super::group::Frame;
use super::handle;
use crate::gizmo::Proj;
use crate::theme::c;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GizmoMode {
    Translate,
    Rotate,
    Scale,
    /// No gizmo over the selection, but the dots of [`super::knobs`].
    Shape,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    Axis(usize),
    /// Move on the plane normal to this axis (1 = the ground, XZ).
    Plane(usize),
    Ring(usize),
    /// The outer ring: rotate around the view axis.
    ViewRing,
    Uniform,
    /// The middle of the Move tool: anywhere on the screen's plane, or over
    /// the surfaces with surface snap.
    Free,
    /// A vertex of the selection (vertex snap).
    Vertex,
}

pub const AXIS_COLORS: [Color32; 3] = [c::AXIS_X, c::AXIS_Y, c::AXIS_Z];
pub const GIZMO_PX: f32 = 90.0;
/// Screen radius of the view ring, past the axis rings (0.85 × the axis).
pub const VIEW_RING_PX: f32 = GIZMO_PX * 1.05;
/// The axis rings' radius, of an axis handle's length.
pub const RING: f32 = 0.85;
/// The two axes spanning the plane normal to `axis` (also the ring's plane).
pub fn plane_axes(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gizmo {
    /// The pivot: what turns and stretches happen about.
    pub origin: Vec3,
    /// World length of an axis handle.
    pub len: f32,
    /// The axes the handles lie along.
    pub frame: Frame,
}

impl Gizmo {
    pub fn new(proj: &Proj, origin: Vec3, frame: Frame) -> Self {
        Gizmo {
            origin,
            len: proj.world_per_px(origin, GIZMO_PX),
            frame,
        }
    }

    fn plane_axes(&self, axis: usize) -> (Vec3, Vec3) {
        let (u, v) = plane_axes(axis);
        (self.frame.axes[u], self.frame.axes[v])
    }

    fn tip(&self, axis: usize) -> Vec3 {
        self.origin + self.frame.axes[axis] * self.len
    }

    fn ring(&self, proj: &Proj, axis: usize) -> Vec<Pos2> {
        let (u, v) = self.plane_axes(axis);
        let r = self.len * RING;
        (0..=64)
            .filter_map(|i| {
                let a = i as f32 / 64.0 * std::f32::consts::TAU;
                proj.project(self.origin + (u * a.cos() + v * a.sin()) * r)
            })
            .collect()
    }

    pub fn hit(&self, proj: &Proj, mode: GizmoMode, mouse: Pos2) -> Option<Handle> {
        let o = proj.project(self.origin)?;
        let near_seg = |a: Pos2, b: Pos2| dist_to_segment(mouse, a, b) < 7.0;
        match mode {
            GizmoMode::Translate | GizmoMode::Scale => {
                if mode == GizmoMode::Translate {
                    // The plane that faces the camera most wins an overlap.
                    let fwd = proj.forward();
                    let facing = |k: usize| self.frame.axes[k].dot(fwd).abs();
                    let mut planes = [0, 1, 2];
                    planes.sort_by(|&a, &b| facing(b).total_cmp(&facing(a)));
                    if let Some(k) = planes.into_iter().find(|&k| {
                        let q = self.plane_quad(proj, k);
                        q.len() == 4 && point_in_quad(mouse, &q)
                    }) {
                        return Some(Handle::Plane(k));
                    }
                    if handle::over_dot(proj, self.origin, mouse) {
                        return Some(Handle::Free);
                    }
                } else if (mouse - o).length() < 9.0 {
                    return Some(Handle::Uniform);
                }
                (0..3)
                    .find(|&k| {
                        proj.project(self.tip(k))
                            .is_some_and(|tip| near_seg(o, tip) && (mouse - o).length() > 8.0)
                    })
                    .map(Handle::Axis)
            }
            GizmoMode::Rotate => (0..3)
                .find(|&k| self.ring(proj, k).windows(2).any(|w| near_seg(w[0], w[1])))
                .map(Handle::Ring)
                .or_else(|| {
                    ((mouse - o).length() - VIEW_RING_PX)
                        .abs()
                        .lt(&6.0)
                        .then_some(Handle::ViewRing)
                }),
            GizmoMode::Shape => None,
        }
    }

    /// The small square of a planar move handle, between the two axes
    /// spanning the plane normal to `axis`.
    fn plane_quad(&self, proj: &Proj, axis: usize) -> Vec<Pos2> {
        let (u, v) = self.plane_axes(axis);
        let (a, b) = (self.len * 0.22, self.len * 0.42);
        [(a, a), (b, a), (b, b), (a, b)]
            .iter()
            .filter_map(|&(x, y)| proj.project(self.origin + u * x + v * y))
            .collect()
    }

    pub fn draw(&self, painter: &egui::Painter, proj: &Proj, mode: GizmoMode, hot: Option<Handle>) {
        let Some(o) = proj.project(self.origin) else {
            return;
        };
        let lit = |h: Handle, base: Color32| {
            if hot == Some(h) {
                Color32::from_rgb(255, 236, 140)
            } else {
                base
            }
        };
        match mode {
            GizmoMode::Translate | GizmoMode::Scale => {
                if mode == GizmoMode::Translate {
                    // Planar handles, tinted like their normal (Unity's
                    // convention: the XZ square is green).
                    for (k, axis_color) in AXIS_COLORS.iter().enumerate() {
                        let q = self.plane_quad(proj, k);
                        if q.len() == 4 {
                            let col = lit(Handle::Plane(k), *axis_color);
                            painter.add(egui::Shape::convex_polygon(
                                q,
                                col.gamma_multiply(0.25),
                                Stroke::new(1.0, col),
                            ));
                        }
                    }
                } else {
                    let col = lit(Handle::Uniform, Color32::WHITE);
                    painter.circle(o, 6.0, col.gamma_multiply(0.3), Stroke::new(1.5, col));
                }
                // Back-to-front so the nearer axis paints last.
                let mut order = [0, 1, 2];
                order.sort_by(|&a, &b| {
                    let depth = |k| proj.depth(self.tip(k));
                    depth(b).total_cmp(&depth(a))
                });
                for k in order {
                    let Some(tip) = proj.project(self.tip(k)) else {
                        continue;
                    };
                    let col = lit(Handle::Axis(k), AXIS_COLORS[k]);
                    painter.line_segment([o, tip], Stroke::new(2.5, col));
                    if mode == GizmoMode::Translate {
                        let dir = (tip - o).normalized();
                        let n = Vec2::new(-dir.y, dir.x);
                        painter.add(egui::Shape::convex_polygon(
                            vec![tip + dir * 12.0, tip + n * 5.5, tip - n * 5.5],
                            col,
                            Stroke::NONE,
                        ));
                    } else {
                        painter.rect_filled(
                            Rect::from_center_size(tip, Vec2::splat(9.0)),
                            2.0,
                            col,
                        );
                    }
                }
                if mode == GizmoMode::Translate {
                    let col = lit(Handle::Free, Color32::WHITE);
                    handle::draw_dot(painter, proj, self.origin, col);
                }
            }
            GizmoMode::Rotate => {
                painter.circle_stroke(o, 3.0, Stroke::new(1.0, Color32::WHITE));
                let col = lit(Handle::ViewRing, Color32::from_white_alpha(170));
                let w = if hot == Some(Handle::ViewRing) {
                    2.5
                } else {
                    1.5
                };
                painter.circle_stroke(o, VIEW_RING_PX, Stroke::new(w, col));
                for (k, axis_color) in AXIS_COLORS.iter().enumerate() {
                    let pts = self.ring(proj, k);
                    let col = lit(Handle::Ring(k), *axis_color);
                    let w = if hot == Some(Handle::Ring(k)) {
                        3.0
                    } else {
                        2.0
                    };
                    painter.add(egui::Shape::line(pts, Stroke::new(w, col)));
                }
            }
            GizmoMode::Shape => {}
        }
    }
}

pub fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

fn point_in_quad(p: Pos2, q: &[Pos2]) -> bool {
    let mut sign = 0.0f32;
    for i in 0..q.len() {
        let a = q[i];
        let b = q[(i + 1) % q.len()];
        let cross = (b - a).x * (p - a).y - (b - a).y * (p - a).x;
        if cross.abs() < 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    // A quad seen edge-on has no area: it must not swallow clicks on the
    // line it collapses to (the axis handles lie on that line).
    sign != 0.0
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use trino_core::Camera3;

    const AXES: [Vec3; 3] = Frame::WORLD.axes;

    /// A view from `eye` at the origin, a pixel of the panel a pixel drawn.
    pub fn view(eye: Vec3, size: (u32, u32)) -> Proj {
        let cam = Camera3 {
            eye,
            target: Vec3::ZERO,
            fov_y: 1.0,
            ..Camera3::DEFAULT
        };
        let panel = Vec2::new(size.0 as f32, size.1 as f32);
        Proj::new(&cam, size, Rect::from_min_size(Pos2::ZERO, panel))
    }

    /// From -Z.
    pub fn front() -> Proj {
        view(Vec3::new(0.0, 0.0, -10.0), (320, 240))
    }

    #[test]
    fn handles_are_hit_where_they_are_drawn() {
        let proj = front();
        let g = Gizmo::new(&proj, Vec3::ZERO, Frame::WORLD);
        let o = proj.project(g.origin).unwrap();
        assert!((g.len - proj.world_per_px(Vec3::ZERO, GIZMO_PX)).abs() < 1e-6);
        let hit = |mode, at| g.hit(&proj, mode, at);
        let x_tip = proj.project(Vec3::new(g.len, 0.0, 0.0)).unwrap();
        let mid_x = o + (x_tip - o) * 0.6;
        assert_eq!(hit(GizmoMode::Translate, mid_x), Some(Handle::Axis(0)));
        assert_eq!(hit(GizmoMode::Scale, mid_x), Some(Handle::Axis(0)));
        let y_tip = proj.project(Vec3::new(0.0, g.len, 0.0)).unwrap();
        let mid_y = o + (y_tip - o) * 0.6;
        assert_eq!(hit(GizmoMode::Translate, mid_y), Some(Handle::Axis(1)));
        // The middle scales everything, or moves anywhere; far away is
        // nothing.
        assert_eq!(hit(GizmoMode::Scale, o), Some(Handle::Uniform));
        assert_eq!(hit(GizmoMode::Translate, o), Some(Handle::Free));
        assert_eq!(hit(GizmoMode::Translate, o + Vec2::splat(150.0)), None);
        // The Z ring (in the XY plane) faces this camera: a point on it hits.
        // (On the diagonal: the X and Y rings are edge-on lines through the
        // axes.)
        let r = g.len * 0.85 * std::f32::consts::FRAC_1_SQRT_2;
        let on_ring = proj.project(Vec3::new(r, r, 0.0)).unwrap();
        assert_eq!(hit(GizmoMode::Rotate, on_ring), Some(Handle::Ring(2)));
        // Inside the rings, away from the edge-on ones (the axis lines),
        // hits nothing.
        assert_eq!(hit(GizmoMode::Rotate, o + Vec2::new(20.0, -20.0)), None);
        // The view ring: outside the axis rings, a circle on the screen.
        let outer = o + Vec2::new(0.0, -VIEW_RING_PX);
        assert_eq!(hit(GizmoMode::Rotate, outer), Some(Handle::ViewRing));
        // A gizmo behind the camera has no handles.
        let behind = Gizmo {
            origin: Vec3::new(0.0, 0.0, -20.0),
            ..g
        };
        assert_eq!(behind.hit(&proj, GizmoMode::Translate, o), None);
    }

    /// Along an entity's own axes the handles turn with it.
    #[test]
    fn local_handles_lie_along_the_entity() {
        let mut s = trino_scene::Scene::new("t");
        let mut e = trino_scene::Entity::new("e");
        e.transform.rot = [0.0, 0.0, 30.0];
        s.entities.push(e);
        let proj = front();
        let frame = Frame::of(&s, &[0]).unwrap();
        let g = Gizmo::new(&proj, Vec3::ZERO, frame);
        for (k, deg) in [(0, 30.0f32), (1, 120.0)] {
            let (sin, cos) = deg.to_radians().sin_cos();
            let at = Vec3::new(cos, sin, 0.0) * (g.len * 0.8);
            let at = proj.project(at).unwrap();
            assert_eq!(
                g.hit(&proj, GizmoMode::Translate, at),
                Some(Handle::Axis(k))
            );
            let world = Gizmo::new(&proj, Vec3::ZERO, Frame::WORLD);
            assert_eq!(world.hit(&proj, GizmoMode::Translate, at), None);
        }
    }

    #[test]
    fn planar_squares_are_hit_unless_seen_edge_on() {
        // From (+X, +Y, -Z) all three are visible.
        let proj = view(Vec3::new(6.0, 7.0, -8.0), (640, 480));
        let g = Gizmo::new(&proj, Vec3::ZERO, Frame::WORLD);
        for k in 0..3 {
            let (u, v) = plane_axes(k);
            let mid = (AXES[u] + AXES[v]) * (g.len * 0.32);
            let at = proj.project(mid).unwrap();
            let hit = g.hit(&proj, GizmoMode::Translate, at);
            assert_eq!(hit, Some(Handle::Plane(k)), "plane {k}");
        }
        // From the front the XZ and YZ squares are lines and take no clicks:
        // the X axis keeps its handle.
        let front = front();
        let g = Gizmo::new(&front, Vec3::ZERO, Frame::WORLD);
        let o = front.project(Vec3::ZERO).unwrap();
        let x_tip = front.project(Vec3::new(g.len, 0.0, 0.0)).unwrap();
        let hit = |at| g.hit(&front, GizmoMode::Translate, at);
        assert_eq!(hit(o + (x_tip - o) * 0.3), Some(Handle::Axis(0)));
        let xy = Vec3::new(g.len * 0.32, g.len * 0.32, 0.0);
        assert_eq!(hit(front.project(xy).unwrap()), Some(Handle::Plane(2)));
    }

    #[test]
    fn distances_to_lines_and_points_in_quads() {
        let seg = (Pos2::ZERO, Pos2::new(10.0, 0.0));
        assert!((dist_to_segment(Pos2::new(5.0, 3.0), seg.0, seg.1) - 3.0).abs() < 1e-5);
        assert!((dist_to_segment(Pos2::new(-4.0, 3.0), seg.0, seg.1) - 5.0).abs() < 1e-5);
        let quad = |p: [(f32, f32); 4]| p.map(|(x, y)| Pos2::new(x, y));
        let q = quad([(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]);
        assert!(point_in_quad(Pos2::new(5.0, 5.0), &q));
        assert!(!point_in_quad(Pos2::new(15.0, 5.0), &q));
        // An edge-on quad (no area) contains nothing. It used to contain
        // every point on its line, so in a level side view the ground-plane
        // handle stole clicks from the X axis.
        let flat = quad([(0.0, 5.0), (4.0, 5.0), (6.0, 5.0), (2.0, 5.0)]);
        assert!(!point_in_quad(Pos2::new(20.0, 5.0), &flat));
        assert!(!point_in_quad(Pos2::new(3.0, 5.0), &flat));
    }
}
