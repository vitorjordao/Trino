//! A drag on the transform gizmo: from where the mouse is to what each
//! selected entity becomes ([`super::group`]), and what the view says of it
//! while it lasts.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use trino_core::Vec3;
use trino_scene::Scene;

use super::gizmo::{
    AXIS_COLORS, Gizmo, GizmoMode, Handle, RING, VIEW_RING_PX, dist_to_segment, plane_axes,
};
use super::group::{Edits, Group};
use super::handle::{self, Along, PointDrag};
use super::snap::{Snap, moved};
use super::turn::{self, M3, V3, between, v3, vec3};
use crate::gizmo::Proj;
use crate::ops;
use crate::theme::c;

const NAMES: [&str; 3] = ["X", "Y", "Z"];

/// A stretch never makes less than this of a size: it would not come back.
const MIN_FACTOR: f32 = 0.01;

/// What the drag has done so far.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    /// Turned by the first about the pivot, then moved.
    Placed(M3, V3),
    /// About the ring's axis, by degrees.
    Turned { axis: Vec3, deg: f32 },
    /// Along the gizmo's axes.
    Stretched(V3),
}

/// A ring that faces the eye by less than this (the sine of the angle it is
/// seen under) is a line on the screen, not a place to measure angles.
const EDGE_ON: f64 = 0.2;

/// A ring held, and how far it turns to keep what is held under the mouse.
#[derive(Clone, Copy, Debug)]
struct Spin {
    pivot: Vec3,
    axis: Vec3,
    /// From the pivot to where the mouse took it, on the ring.
    from: V3,
    /// Seen edge on: the way the half of it held goes on the screen as it
    /// turns, degrees a pixel.
    edge: Option<Vec2>,
}

impl Spin {
    fn begin(proj: &Proj, pivot: Vec3, axis: Vec3, radius: f32, mouse: Pos2) -> Option<Spin> {
        let axis = turn::unit(axis);
        let mut spin = Spin {
            pivot,
            axis,
            from: [0.0; 3],
            edge: None,
        };
        let sight = between(proj.eye, pivot);
        let facing = turn::dot(v3(axis), sight) / turn::len(sight);
        let edge = facing.abs() < EDGE_ON;
        let from = if edge {
            // The middle of its near half: from the pivot toward the eye, on
            // its plane.
            let off = turn::dot(v3(axis), sight);
            std::array::from_fn(|i| v3(axis)[i] * off - sight[i])
        } else {
            spin.toward(proj, mouse)
        };
        let len = turn::len(from);
        spin.from = from.map(|v| v / len * f64::from(radius));
        if edge {
            if spin.far_half(proj, mouse) {
                spin.from = spin.from.map(|v| -v);
            }
            let goes = proj.project(spin.at(1.0, 1.0))? - proj.project(spin.at(-1.0, 1.0))?;
            spin.edge = Some(goes * (2.0 / goes.length_sq()));
        }
        (len > 0.0).then_some(spin)
    }

    /// Of a ring seen edge on, `from` in the middle of its near half: is the
    /// mouse on the other one? They are two lines, some pixels from one
    /// another, and go opposite ways as the ring turns: the near half shows
    /// the eye its outside, the far one its inside.
    fn far_half(&self, proj: &Proj, mouse: Pos2) -> bool {
        const N: i32 = 128;
        let mut off = [f32::MAX; 2];
        let mut last = None;
        for i in 0..=N {
            let p = self.at(i as f32 * (360.0 / N as f32), 1.0);
            let Some(px) = proj.project(p) else {
                last = None;
                continue;
            };
            let inside = turn::dot(between(p, proj.eye), between(self.pivot, p)) < 0.0;
            if let Some(from) = last.replace(px) {
                let far = &mut off[usize::from(inside)];
                *far = far.min(dist_to_segment(mouse, from, px));
            }
        }
        off[1] < off[0]
    }

    /// The way from the pivot to where the mouse's ray meets the ring's
    /// plane. (Not the place itself: a way there is past the horizon too,
    /// and it goes on from the one before it.)
    fn toward(&self, proj: &Proj, mouse: Pos2) -> V3 {
        let (_, dir) = proj.ray(mouse);
        let (axis, dir, sight) = (v3(self.axis), v3(dir), between(proj.eye, self.pivot));
        let k = turn::dot(dir, axis) / turn::dot(sight, axis);
        std::array::from_fn(|i| dir[i] - sight[i] * k)
    }

    /// The turn that takes the point held under `mouse`, degrees.
    fn turned(&self, proj: &Proj, start: Pos2, mouse: Pos2) -> f32 {
        if let Some(way) = self.edge {
            return (mouse - start).dot(way);
        }
        let to = self.toward(proj, mouse);
        let across = turn::dot(v3(self.axis.cross(vec3(self.from))), to);
        // (`from` and its cross are as long as each other.)
        across.atan2(turn::dot(self.from, to)).to_degrees() as f32
    }

    /// The point held after `deg`, `far` times as far from the pivot.
    fn at(&self, deg: f32, far: f32) -> Vec3 {
        self.pivot + vec3(turn::apply(&turn::about(self.axis, deg), self.from)) * far
    }
}

/// An in-progress gizmo drag.
pub struct Drag {
    pub handle: Handle,
    /// The tool it is of. (Axis handles are shared by move and scale.)
    pub mode: GizmoMode,
    /// The gizmo turns with the entity (local axes).
    local: bool,
    group: Group,
    /// As it was when the drag began.
    gizmo: Gizmo,
    /// Where the active entity was: what lands on the grid.
    active: Vec3,
    /// The active entity's scale, which the Scale tool's axes are along:
    /// what lands on a step.
    scale: Option<[f32; 3]>,
    start_mouse: Pos2,
    origin_px: Pos2,
    held: Option<PointDrag>,
    spin: Option<Spin>,
    change: Change,
}

impl Drag {
    /// Take `handle` of `gizmo` with the mouse at `mouse`: `selected` are
    /// the entities that change, `active` the one whose axes and place lead.
    /// `at` is the vertex taken, for [`Handle::Vertex`]. `None` where the
    /// handle has nowhere to go (seen edge on).
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        mode: GizmoMode,
        handle: Handle,
        gizmo: &Gizmo,
        local: bool,
        proj: &Proj,
        mouse: Pos2,
        scene: &Scene,
        selected: &[Vec<usize>],
        active: &[usize],
        at: Option<Vec3>,
    ) -> Option<Drag> {
        let origin_px = proj.project(gizmo.origin)?;
        let group = Group::new(scene, selected);
        let axes = gizmo.frame.axes;
        let along = match handle {
            Handle::Axis(k) => Some(Along::Line(axes[k])),
            Handle::Plane(k) => Some(Along::Plane(axes[k])),
            Handle::Free | Handle::Vertex => Some(handle::screen(proj)),
            Handle::Ring(_) | Handle::ViewRing | Handle::Uniform => None,
        };
        let held = match along {
            Some(along) => Some(PointDrag::begin(
                proj,
                mouse,
                at.unwrap_or(gizmo.origin),
                along,
            )?),
            None => None,
        };
        let spin = match handle {
            Handle::Ring(k) => Some((axes[k], gizmo.len * RING)),
            Handle::ViewRing => {
                let radius = proj.world_per_px(gizmo.origin, VIEW_RING_PX);
                Some((proj.forward(), radius))
            }
            _ => None,
        };
        let spin = match spin {
            Some((axis, radius)) => Some(Spin::begin(proj, gizmo.origin, axis, radius, mouse)?),
            None => None,
        };
        let mut drag = Drag {
            handle,
            mode,
            local,
            gizmo: *gizmo,
            active: ops::world_position(scene, active)?,
            scale: group.start(active).map(|t| t.scale),
            group,
            start_mouse: mouse,
            origin_px,
            held,
            spin,
            change: Change::Placed(turn::IDENTITY, [0.0; 3]),
        };
        drag.change = drag.nothing();
        Some(drag)
    }

    /// What it does at its start.
    fn nothing(&self) -> Change {
        match (self.spin, self.mode) {
            (Some(s), _) => Change::Turned {
                axis: s.axis,
                deg: 0.0,
            },
            (None, GizmoMode::Scale) => Change::Stretched([1.0; 3]),
            (None, _) => Change::Placed(turn::IDENTITY, [0.0; 3]),
        }
    }

    /// The selection as the drag found it.
    pub fn starts(&self) -> Edits {
        self.group.starts()
    }

    /// The point the mouse holds, as it was when the drag began.
    pub fn grabbed(&self) -> Vec3 {
        self.held.map_or(self.gizmo.origin, |h| h.at)
    }

    pub fn pivot(&self) -> Vec3 {
        self.gizmo.origin
    }

    pub fn active(&self) -> Vec3 {
        self.active
    }

    /// Follow the mouse to `mouse`. Where it leads nowhere (past the
    /// horizon) things stay as they last were.
    pub fn update(&mut self, proj: &Proj, mouse: Pos2, snap: &Snap) -> Edits {
        // (Back at its start it is the file's own numbers: not a step, nor
        // what the way to the screen and back leaves of a digit.)
        if mouse == self.start_mouse {
            self.change = self.nothing();
            return self.edits();
        }
        let to = self.held.and_then(|h| Some((h, h.to(proj, mouse)?)));
        match self.handle {
            Handle::Ring(_) | Handle::ViewRing => {
                if let Some(s) = self.spin {
                    let deg = snap.angle(s.turned(proj, self.start_mouse, mouse));
                    self.change = Change::Turned { axis: s.axis, deg };
                }
            }
            Handle::Uniform => {
                let d = mouse - self.start_mouse;
                let f = (1.0 + (d.x - d.y) * 0.006).max(MIN_FACTOR);
                // (By the largest part of the scale.)
                let most = |s: [f32; 3]| s.into_iter().fold(0.0, |m, s| f32::max(m, s.abs()));
                self.change = Change::Stretched([snapped(f, self.scale.map(most), snap); 3]);
            }
            Handle::Axis(k) if self.mode == GizmoMode::Scale => {
                if let Some((h, to)) = to {
                    let far = (to - h.at).dot(self.gizmo.frame.axes[k]);
                    let f = (1.0 + far / self.gizmo.len).max(MIN_FACTOR);
                    let mut by = [1.0; 3];
                    by[k] = snapped(f, self.scale.map(|s| s[k]), snap);
                    self.change = Change::Stretched(by);
                }
            }
            Handle::Axis(_) | Handle::Plane(_) | Handle::Free | Handle::Vertex => {
                if let Some((h, to)) = to {
                    let a = self.gizmo.frame.axes;
                    let axes = match self.handle {
                        Handle::Axis(k) => vec![a[k]],
                        Handle::Plane(k) => vec![a[plane_axes(k).0], a[plane_axes(k).1]],
                        _ => a.to_vec(),
                    };
                    let to = self.active + (to - h.at);
                    let to = snap.position(self.active, to, &moved(self.active, to, axes));
                    self.change = Change::Placed(turn::IDENTITY, between(self.active, to));
                }
            }
        }
        self.edits()
    }

    /// Put everything turned by `by` about the pivot and moved by `shift`,
    /// whatever the mouse says: on a vertex, on a surface.
    pub fn place(&mut self, by: M3, shift: V3) -> Edits {
        self.change = Change::Placed(by, shift);
        self.edits()
    }

    /// What the selection is now.
    pub fn edits(&self) -> Edits {
        let g = &self.gizmo;
        match self.change {
            Change::Placed(by, shift) => self.group.placed(g.origin, &by, shift),
            Change::Turned { axis, deg } => self.group.turned(g.origin, axis, deg),
            Change::Stretched(by) => self.group.stretched(g.origin, &g.frame, by),
        }
    }

    /// The gizmo where the drag has taken it.
    pub fn gizmo(&self, proj: &Proj) -> Gizmo {
        let (by, shift) = match self.change {
            Change::Placed(by, shift) => (by, shift),
            Change::Turned { axis, deg } => (turn::about(axis, deg), [0.0; 3]),
            Change::Stretched(_) => (turn::IDENTITY, [0.0; 3]),
        };
        let frame = if self.local {
            self.gizmo.frame.turned(&by)
        } else {
            self.gizmo.frame
        };
        Gizmo::new(proj, self.gizmo.origin + vec3(shift), frame)
    }

    /// What the drag does, drawn over the gizmo: the angle swept (an arc
    /// with its degrees), the distance or the scale factor, and with
    /// snapping on the notches it snaps to.
    pub fn feedback(&self, painter: &egui::Painter, proj: &Proj, mouse: Pos2, snap: &Snap) {
        let label = |at: Pos2, text: String| label(painter, at, text);
        match self.change {
            Change::Turned { deg, .. } => {
                let Some(s) = self.spin else { return };
                let at = |deg: f32, far: f32| proj.project(s.at(deg, far));
                // A notch every snap step around the ring, where they don't
                // run into each other.
                let step = snap.steps.angle;
                let px = VIEW_RING_PX * step.to_radians();
                if snap.on && px > 3.0 {
                    let tick = Stroke::new(1.0, Color32::from_white_alpha(150));
                    for i in 0..(360.0 / step) as usize {
                        let deg = i as f32 * step;
                        if let (Some(a), Some(b)) = (at(deg, 0.95), at(deg, 1.05)) {
                            painter.line_segment([a, b], tick);
                        }
                    }
                }
                // A fan on the ring's plane, from the pivot.
                let steps = ((deg.abs() / 4.0).ceil() as usize).max(1);
                let mut pie = vec![self.origin_px];
                pie.extend((0..=steps).filter_map(|i| at(deg * i as f32 / steps as f32, 1.0)));
                for w in pie[1..].windows(2) {
                    painter.add(egui::Shape::convex_polygon(
                        vec![self.origin_px, w[0], w[1]],
                        c::ACCENT.gamma_multiply(0.22),
                        Stroke::NONE,
                    ));
                }
                painter.add(egui::Shape::line(pie, Stroke::new(1.5, c::ACCENT_TEXT)));
                if let Some(end) = at(deg, 1.25) {
                    label(end, format!("{deg:+.1}°"));
                }
            }
            Change::Stretched(by) => {
                let k = match self.handle {
                    Handle::Axis(k) => k,
                    _ => 0,
                };
                label(mouse + Vec2::new(14.0, 10.0), format!("×{:.2}", by[k]));
            }
            Change::Placed(_, shift) => {
                let axes = self.gizmo.frame.axes;
                let moved = |k: usize| {
                    let d = turn::dot(shift, v3(axes[k])) + 0.0;
                    format!("{}{d:+.2}", NAMES[k])
                };
                match self.handle {
                    Handle::Axis(k) => {
                        if snap.on {
                            self.notches(painter, proj, k, snap);
                        }
                        let at = self.gizmo.origin + vec3(shift);
                        let at = proj.project(at).unwrap_or(self.origin_px);
                        label(at + Vec2::new(10.0, 8.0), moved(k));
                    }
                    Handle::Plane(k) => {
                        let (u, v) = plane_axes(k);
                        let text = format!("{} {}", moved(u), moved(v));
                        label(mouse + Vec2::new(14.0, 10.0), text);
                    }
                    _ => {
                        let text = format!("{} {} {}", moved(0), moved(1), moved(2));
                        label(mouse + Vec2::new(14.0, 10.0), text);
                    }
                }
            }
        }
    }

    /// Where along axis `k` the drag stops: every step from its start, or
    /// the grid's own places.
    fn notches(&self, painter: &egui::Painter, proj: &Proj, k: usize, snap: &Snap) {
        let axis = self.gizmo.frame.axes[k];
        let step = snap.steps.length;
        let px = step / proj.world_per_px(self.gizmo.origin, 1.0);
        // (Closer than that they are a bar.)
        if px < 3.0 {
            return;
        }
        let from = self.active;
        let first = snap.position(from, from, &[axis]) - from;
        let Some(tip) = proj.project(self.gizmo.origin + axis * self.gizmo.len) else {
            return;
        };
        let dir = (tip - self.origin_px).normalized();
        let n = Vec2::new(-dir.y, dir.x);
        let stroke = Stroke::new(1.0, AXIS_COLORS[k].gamma_multiply(0.8));
        let count = (400.0 / px).min(80.0) as i32;
        for i in -count..=count {
            let at = self.gizmo.origin + first + axis * (i as f32 * step);
            if let Some(p) = proj.project(at) {
                let w = if i % 4 == 0 { 5.0 } else { 3.0 };
                painter.line_segment([p - n * w, p + n * w], stroke);
            }
        }
    }
}

/// The factor that takes `scale` to a step (the factor itself on a step,
/// for a size the entity does not have a number for).
fn snapped(f: f32, scale: Option<f32>, snap: &Snap) -> f64 {
    if !snap.on {
        return f64::from(f);
    }
    let one = scale.filter(|s| *s != 0.0).unwrap_or(1.0);
    let step = snap.steps.scale;
    let to = snap.scale(one * f);
    // Not to nothing: the first step on its own side.
    let to = if to == 0.0 { step.copysign(one) } else { to };
    f64::from(to) / f64::from(one)
}

/// A line of text by the mouse, on a plate.
pub fn label(painter: &egui::Painter, at: Pos2, text: String) {
    let font = egui::FontId::monospace(11.0);
    let galley = painter.layout_no_wrap(text, font, Color32::WHITE);
    let rect = Rect::from_min_size(at, galley.size()).expand(3.0);
    painter.rect_filled(rect, 3.0, c::BG0.gamma_multiply(0.85));
    painter.galley(at, galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::super::gizmo::VIEW_RING_PX;
    use super::super::gizmo::tests::{front, view};
    use super::super::group::Frame;
    use super::super::snap::Steps;
    use super::*;
    use crate::gizmo::OrbitCam;
    use trino_core::Camera3;
    use trino_scene::{Entity, Transform};

    const OFF: Snap = Snap {
        on: false,
        steps: Steps {
            length: 0.25,
            angle: 15.0,
            scale: 0.05,
            grid: false,
        },
    };
    const ON: Snap = Snap { on: true, ..OFF };
    const GRID: Snap = Snap {
        on: true,
        steps: Steps {
            grid: true,
            ..OFF.steps
        },
    };

    fn one(t: Transform) -> Scene {
        let mut s = Scene::new("t");
        let mut e = Entity::new("e");
        e.transform = t;
        s.entities.push(e);
        s
    }

    /// Take `handle` of the first entity's gizmo at `from`.
    fn take(
        s: &Scene,
        proj: &Proj,
        mode: GizmoMode,
        handle: Handle,
        local: bool,
        from: Pos2,
    ) -> Option<Drag> {
        let frame = if local {
            Frame::of(s, &[0]).unwrap()
        } else {
            Frame::WORLD
        };
        let g = Gizmo::new(proj, ops::world_position(s, &[0]).unwrap(), frame);
        let all: Vec<Vec<usize>> = (0..s.entities.len()).map(|i| vec![i]).collect();
        Drag::begin(mode, handle, &g, local, proj, from, s, &all, &[0], None)
    }

    #[test]
    fn a_drag_moves_scales_and_turns() {
        use GizmoMode::{Rotate, Scale, Translate};
        let proj = front();
        let s = one(Transform::default());
        let o = proj.project(Vec3::ZERO).unwrap();
        let px = 1.0 / proj.world_per_px(Vec3::ZERO, 1.0);
        let len = proj.world_per_px(Vec3::ZERO, 90.0);
        let right = |m: f32| o + Vec2::new(px * m, 0.0);

        // 1.1 m along X: four steps of 0.25.
        let mut d = take(&s, &proj, Translate, Handle::Axis(0), false, o).unwrap();
        let free = d.update(&proj, right(1.1), &OFF)[0].1;
        assert!((free.pos[0] - 1.1).abs() < 1e-3, "{:?}", free.pos);
        let t = d.update(&proj, right(1.1), &ON)[0].1;
        assert_eq!(t.pos, [1.0, 0.0, 0.0]);
        assert_eq!(d.gizmo(&proj).origin, Vec3::new(1.0, 0.0, 0.0));

        // The same handle of the Scale tool: as long again is twice the size.
        let mut d = take(&s, &proj, Scale, Handle::Axis(0), false, o).unwrap();
        let t = d.update(&proj, right(len), &ON)[0].1;
        assert_eq!((t.scale, t.pos), ([2.0, 1.0, 1.0], [0.0; 3]));
        // Past nothing it stops short of nothing.
        let t = d.update(&proj, right(-3.0 * len), &OFF)[0].1;
        assert_eq!(t.scale, [0.01, 1.0, 1.0]);
        let t = d.update(&proj, right(-3.0 * len), &ON)[0].1;
        assert_eq!(t.scale, [0.05, 1.0, 1.0], "the first step");

        let mut d = take(&s, &proj, Scale, Handle::Uniform, false, o).unwrap();
        let t = d.update(&proj, o + Vec2::new(50.0, 0.0), &OFF)[0].1;
        assert!(t.scale[0] > 1.2 && t.scale == [t.scale[0]; 3]);

        // A quarter turn on the Z ring.
        let start = o + Vec2::new(40.0, 0.0);
        let mut d = take(&s, &proj, Rotate, Handle::Ring(2), false, start).unwrap();
        let t = d.update(&proj, o + Vec2::new(0.0, 40.0), &ON)[0].1;
        assert_eq!((t.rot[0], t.rot[1], t.rot[2].abs()), (0.0, 0.0, 90.0));
        assert_eq!(t.quat, None, "no exact rotation where there was none");
        // Around the view ring it is the same from here.
        let start = o + Vec2::new(VIEW_RING_PX, 0.0);
        let mut d = take(&s, &proj, Rotate, Handle::ViewRing, false, start).unwrap();
        let v = d.update(&proj, o + Vec2::new(0.0, VIEW_RING_PX), &ON)[0].1;
        assert_eq!(v.rot, t.rot);
    }

    /// What the mouse takes hold of on a ring stays under it, wherever the
    /// entity is in the view and whichever side of the ring shows: for an
    /// entity away from the middle that is not the side the view's own
    /// direction says. A ring seen edge on follows with the half taken.
    #[test]
    fn a_ring_keeps_what_it_holds_under_the_mouse() {
        let v = Vec3::new;
        let looks = |eye: Vec3, target: Vec3| Camera3 {
            eye,
            target,
            fov_y: 1.0,
            ..Camera3::DEFAULT
        };
        let mut ortho = OrbitCam::default();
        ortho.ortho = true;
        let cameras = [
            looks(v(0.0, 0.0, -10.0), Vec3::ZERO),
            looks(v(0.0, 0.0, 10.0), Vec3::ZERO),
            // A person's height, two degrees up.
            looks(v(0.0, 1.7, -6.0), v(0.0, 1.91, 0.0)),
            looks(v(4.0, 6.0, -8.0), Vec3::ZERO),
            looks(v(-7.0, -3.0, 2.0), Vec3::ZERO),
            OrbitCam::default().camera(),
            ortho.camera(),
        ];
        let places = [
            Vec3::ZERO,
            v(-3.0, 0.0, 0.0),
            v(3.0, 0.0, 0.0),
            v(0.0, -2.0, 0.0),
            v(0.0, 2.0, 0.0),
            v(-2.0, -1.5, 1.0),
            v(2.0, 1.5, -1.0),
        ];
        let panel = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let (mut open, mut edge, mut other_side, mut far) = (0, 0, 0, 0);
        let mut most = [0.0f32; 2];
        for (c, cam) in cameras.iter().enumerate() {
            let proj = Proj::new(cam, (800, 600), panel);
            for at in places {
                let s = one(Transform {
                    pos: [at.x, at.y, at.z],
                    ..Transform::default()
                });
                let g = Gizmo::new(&proj, at, Frame::WORLD);
                let sight = turn::unit(at - proj.eye);
                for ring in [
                    Handle::Ring(0),
                    Handle::Ring(1),
                    Handle::Ring(2),
                    Handle::ViewRing,
                ] {
                    let (axis, r) = match ring {
                        Handle::Ring(k) => (g.frame.axes[k], g.len * RING),
                        _ => (proj.forward(), proj.world_per_px(at, VIEW_RING_PX)),
                    };
                    let facing = axis.dot(sight);
                    // Its near side, and the points around from there.
                    // (Seen flat on it has none: from any of them.)
                    let near = if facing.abs() > 0.999 {
                        axis.cross(v(axis.y, axis.z, axis.x))
                    } else {
                        axis * facing - sight
                    };
                    let near = turn::unit(near) * r;
                    let on = |deg: f32| vec3(turn::apply(&turn::about(axis, deg), v3(near)));
                    let edge_on = f64::from(facing.abs()) < EDGE_ON;
                    // (Edge on, from the middle of either half.)
                    let (starts, apart) = if edge_on { (2, 180.0) } else { (24, 15.0) };
                    for i in 0..starts {
                        for by in [15.0, -15.0] {
                            let held = on(i as f32 * apart);
                            let to = on(i as f32 * apart + by);
                            let [from, to] = [held, to].map(|p| proj.project(at + p).unwrap());
                            if !panel.contains(from) {
                                continue;
                            }
                            // (The two halves on one line: it is the near one.)
                            let near = |d: i32| proj.project(at + on(d as f32)).unwrap();
                            let nearest = |d| (near(d) - from).length();
                            let gap = (-90..=90).map(nearest).fold(f32::MAX, f32::min);
                            if edge_on && i == 1 && gap < 1.0 {
                                continue;
                            }
                            far += usize::from(edge_on && i == 1);
                            let d = take(&s, &proj, GizmoMode::Rotate, ring, false, from);
                            let Some(mut d) = d else {
                                panic!(
                                    "camera {c}, {at:?}, {ring:?}, {i}: {from:?}, facing {facing}"
                                );
                            };
                            let t = d.update(&proj, to, &OFF)[0].1;
                            let now = proj.project(t.matrix().transform_point(held)).unwrap();
                            let off = (now - to).length();
                            most[usize::from(edge_on)] = off.max(most[usize::from(edge_on)]);
                            open += usize::from(!edge_on);
                            edge += usize::from(edge_on);
                            let forward = axis.dot(proj.forward());
                            other_side += usize::from((forward < 0.0) != (facing < 0.0));
                        }
                    }
                }
            }
        }
        assert!(most[0] < 0.3 && most[1] < 1.0, "{most:?} px");
        assert!(
            open > 4000 && edge > 20 && other_side > 200 && far > 10,
            "{open} {edge} {other_side} {far}"
        );
    }

    /// The ring of a thing on the floor, seen by someone standing some way
    /// off: two lines some pixels apart. Wherever either is taken, what is
    /// under the mouse goes the way the mouse goes.
    #[test]
    fn a_ring_edge_on_turns_with_the_mouse_from_either_half() {
        let panel = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
        let (mut far, mut near) = (0, 0);
        for (x, away) in [
            (0.0, 8.9),
            (0.0, 9.0),
            (3.0, 11.0),
            (-5.0, 14.0),
            (0.0, 25.0),
        ] {
            for up in [1.7, -1.7] {
                let eye = Vec3::new(0.0, up, 0.0);
                let cam = Camera3 {
                    eye,
                    target: eye + Vec3::new(0.0, 0.0, 1.0),
                    fov_y: 1.0,
                    ..Camera3::DEFAULT
                };
                let proj = Proj::new(&cam, (1280, 720), panel);
                let at = Vec3::new(x, 0.0, away);
                let s = one(Transform {
                    pos: [at.x, at.y, at.z],
                    ..Transform::default()
                });
                let g = Gizmo::new(&proj, at, Frame::WORLD);
                let r = g.len * RING;
                let facing = turn::unit(at - eye).y;
                assert!(f64::from(facing.abs()) < EDGE_ON, "{facing}");
                // From the point nearest the eye all around. The near half ends
                // where the sight only touches the ring, short of a quarter.
                let start = (eye.x - at.x).atan2(eye.z - at.z).to_degrees();
                let flat = (at.x * at.x + at.z * at.z).sqrt();
                let end = (r / flat).acos().to_degrees();
                assert!((60.0..88.0).contains(&end), "{end}");
                for i in 0..360 {
                    let deg = i as f32;
                    let past = deg.min(360.0 - deg) - end;
                    // (There it goes along the sight, and by it hardly moves.)
                    if past.abs() < 3.5 {
                        continue;
                    }
                    let (by, least) = if past.abs() < 25.0 {
                        (1.0, 0.0)
                    } else {
                        (12.0, 0.2)
                    };
                    let a = (start + deg).to_radians();
                    let held = Vec3::new(a.sin(), 0.0, a.cos()) * r;
                    let from = proj.project(at + held).unwrap();
                    for pull in [by, -by] {
                        let to = from + Vec2::new(pull, 0.0);
                        let d = take(&s, &proj, GizmoMode::Rotate, Handle::Ring(1), false, from);
                        let t = d.unwrap().update(&proj, to, &OFF)[0].1;
                        let now = proj.project(t.matrix().transform_point(held)).unwrap();
                        let went = (now.x - from.x) / pull;
                        assert!(
                            went > least && went < 2.0,
                            "{at:?}, eye {up}, {deg} degrees, {pull}: {went}"
                        );
                    }
                    if past > 0.0 {
                        far += 1;
                    } else {
                        near += 1;
                    }
                }
            }
        }
        assert!(far > 1000 && near > 1000, "{far} {near}");
    }

    /// Far from a slanted ring, over its plane's horizon too, the turn goes
    /// on smoothly.
    #[test]
    fn a_turn_does_not_jump_at_the_horizon() {
        let proj = view(Vec3::new(0.0, 4.0, -10.0), (640, 480));
        let s = one(Transform::default());
        let o = proj.project(Vec3::ZERO).unwrap();
        let start = o + Vec2::new(76.0, 0.0);
        let mut d = take(&s, &proj, GizmoMode::Rotate, Handle::Ring(1), false, start).unwrap();
        let mut last = 0.0;
        for i in 1..200 {
            // Up the right of the picture, far over the horizon.
            d.update(&proj, o + Vec2::new(200.0, i as f32 * -10.0), &OFF);
            let Change::Turned { deg, .. } = d.change else {
                panic!("{:?}", d.change)
            };
            assert!((deg - last).abs() < 12.0, "{i}: {last} to {deg}");
            last = deg;
        }
    }

    /// Taken anywhere and back, every number of the file has its bits,
    /// whatever the tool and the steps.
    #[test]
    fn a_drag_back_has_the_files_bits() {
        let mut seed = 0x2545_f491_u32;
        let mut any = |lo: f32, hi: f32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            lo + (hi - lo) * (seed as f32 / u32::MAX as f32)
        };
        let proj = view(Vec3::new(3.0, 4.0, -9.0), (640, 480));
        let bits = |edits: &Edits| -> Vec<u32> {
            let all = |t: &Transform| [t.pos, t.rot, t.scale].concat();
            edits
                .iter()
                .flat_map(|e| all(&e.1))
                .map(f32::to_bits)
                .collect()
        };
        let (mut taken, mut moved) = (0, 0);
        for i in 0..200 {
            let mut parent = Entity::new("parent").at([any(-1.0, 1.0), 0.0, any(-1.0, 1.0)]);
            parent.transform.rot = [any(-90.0, 90.0), any(-180.0, 180.0), 0.0];
            parent.transform.scale = [any(0.3, 2.0), any(0.3, 2.0), any(-2.0, -0.3)];
            let mut kid = Entity::new("kid").at([any(-1.0, 1.0), any(-1.0, 1.0), 0.0]);
            kid.transform.rot = [any(-90.0, 90.0), any(-180.0, 180.0), 0.0];
            kid.transform.scale = [any(0.2, 3.0), any(0.2, 3.0), any(0.2, 3.0)];
            parent.children.push(kid);
            let mut s = Scene::new("t");
            s.entities.push(parent);
            s.entities
                .push(Entity::new("other").at([any(-1.0, 1.0), 0.0, 0.0]));
            let all = [vec![0, 0], vec![1]];
            let at = ops::world_position(&s, &all[0]).unwrap();
            use GizmoMode::{Rotate, Scale, Translate};
            for (mode, handle) in [
                (Translate, Handle::Axis(i % 3)),
                (Translate, Handle::Plane(i % 3)),
                (Translate, Handle::Free),
                (Rotate, Handle::Ring(i % 3)),
                (Rotate, Handle::ViewRing),
                (Scale, Handle::Axis(i % 3)),
                (Scale, Handle::Uniform),
            ] {
                for frame in [Frame::WORLD, Frame::of(&s, &all[0]).unwrap()] {
                    let g = Gizmo::new(&proj, at, frame);
                    let start = proj.project(at).unwrap() + Vec2::new(31.0, -17.0);
                    let d = Drag::begin(
                        mode, handle, &g, true, &proj, start, &s, &all, &all[0], None,
                    );
                    let Some(mut d) = d else { continue };
                    let was = d.starts();
                    for snap in [OFF, ON, GRID] {
                        let there = d.update(&proj, start + Vec2::new(37.0, 53.0), &snap);
                        // (Past a plane's horizon it stays.)
                        moved += usize::from(bits(&there) != bits(&was));
                        let back = d.update(&proj, start, &snap);
                        assert_eq!(bits(&back), bits(&was), "{mode:?} {handle:?} {snap:?}");
                        taken += 1;
                    }
                }
            }
        }
        assert!(taken > 7000 && moved > 6500, "{taken} {moved}");
    }

    /// An exact rotation (issue #327) follows the angles, and back at the
    /// start it is the file's, to the bit.
    #[test]
    fn a_drag_back_to_its_start_changes_nothing() {
        let proj = front();
        let s = one(Transform {
            pos: [0.1, 0.2, 0.3],
            quat: Some([-0.0, 1.0e-20, 0.0, 2.0]),
            ..Transform::default()
        });
        let was = s.entities[0].transform;
        let at = proj
            .project(ops::world_position(&s, &[0]).unwrap())
            .unwrap();
        let start = at + Vec2::new(40.0, 0.0);
        let mut d = take(&s, &proj, GizmoMode::Rotate, Handle::Ring(2), false, start).unwrap();
        let t = d.update(&proj, at + Vec2::new(0.0, 40.0), &ON)[0].1;
        let q = trino_core::Quat::from_euler_degrees(t.rot);
        assert_eq!(t.quat, Some([q.x, q.y, q.z, q.w]));
        assert_eq!(t.rotation_mismatch(), None);
        let bits = |t: &Transform| t.quat.unwrap().map(f32::to_bits);
        for snap in [ON, OFF] {
            let back = d.update(&proj, start, &snap)[0].1;
            assert_eq!((back, bits(&back)), (was, bits(&was)));
        }
        // `rot` says another rotation than the one drawn: the drag goes on
        // from what is seen.
        let mut off = s.clone();
        let half = std::f32::consts::FRAC_1_SQRT_2;
        off.entities[0].transform.quat = Some([0.0, 0.0, half, half]);
        let was_off = off.entities[0].transform;
        let mut d = take(
            &off,
            &proj,
            GizmoMode::Rotate,
            Handle::Ring(2),
            false,
            start,
        )
        .unwrap();
        let t = d.update(&proj, at + Vec2::new(39.95, 2.0), &OFF)[0].1;
        let seen = was_off.rotation().angle(t.rotation()).to_degrees();
        assert!(seen > 1.0 && seen < 5.0, "{seen}: {t:?}");
        let mut d = take(&s, &proj, GizmoMode::Translate, Handle::Axis(1), false, at).unwrap();
        d.update(&proj, at + Vec2::new(0.0, 80.0), &ON);
        assert_eq!(d.update(&proj, at, &ON)[0].1, was);
    }

    #[test]
    fn squares_move_on_their_plane() {
        let proj = view(Vec3::new(6.0, 7.0, -8.0), (640, 480));
        let s = one(Transform::default());
        let axes = Frame::WORLD.axes;
        for k in 0..3 {
            let (u, v) = (axes[plane_axes(k).0], axes[plane_axes(k).1]);
            let from = (u + v) * 0.3;
            let at = proj.project(from).unwrap();
            let to = proj.project(from + u * 1.1 + v * 0.6).unwrap();
            let mode = GizmoMode::Translate;
            let mut d = take(&s, &proj, mode, Handle::Plane(k), false, at).unwrap();
            let p = |t: Transform| Vec3::new(t.pos[0], t.pos[1], t.pos[2]);
            let free = p(d.update(&proj, to, &OFF)[0].1) - (u * 1.1 + v * 0.6);
            assert!(free.dot(free).sqrt() < 0.02, "{k}: {free:?}");
            let snapped = d.update(&proj, to, &ON)[0].1;
            assert_eq!(p(snapped), u * 1.0 + v * 0.5, "{k}");
        }
    }

    /// The middle of the Move tool goes anywhere on the screen's plane.
    #[test]
    fn the_middle_moves_across_the_view() {
        let proj = front();
        let s = one(Transform::default());
        let at = proj.project(Vec3::ZERO).unwrap();
        let to = proj.project(Vec3::new(1.6, -0.9, 0.0)).unwrap();
        let mut d = take(&s, &proj, GizmoMode::Translate, Handle::Free, false, at).unwrap();
        assert_eq!(d.update(&proj, to, &ON)[0].1.pos, [1.5, -1.0, 0.0]);
    }

    /// Along the entity's own axis, by its own scale.
    #[test]
    fn local_axes_lead_all_three_tools() {
        let proj = front();
        let s = one(Transform {
            rot: [0.0, 0.0, 90.0],
            scale: [2.0, 1.0, 1.0],
            ..Transform::default()
        });
        let o = proj.project(Vec3::ZERO).unwrap();
        let len = proj.world_per_px(Vec3::ZERO, 90.0);
        // Its X is the world's Y.
        let up = |m: f32| proj.project(Vec3::new(0.0, m, 0.0)).unwrap();
        let x = Handle::Axis(0);
        let mut d = take(&s, &proj, GizmoMode::Translate, x, true, o).unwrap();
        let t = d.update(&proj, up(1.02), &ON)[0].1;
        assert_eq!(t.pos.map(f32::abs), [0.0, 1.0, 0.0]);
        let mut d = take(&s, &proj, GizmoMode::Scale, x, true, o).unwrap();
        let t = d.update(&proj, up(len * 0.5), &ON)[0].1;
        assert_eq!(t.scale, [3.0, 1.0, 1.0]);
        // Turned about its own Z, its gizmo turns with it; the world's not.
        let start = o + Vec2::new(40.0, 0.0);
        for (local, x) in [(true, 1.0), (false, 0.0)] {
            let ring = Handle::Ring(2);
            let mut d = take(&s, &proj, GizmoMode::Rotate, ring, local, start).unwrap();
            let was = d.gizmo(&proj).frame.axes[0];
            d.update(&proj, o + Vec2::new(0.0, 40.0), &ON);
            let now = d.gizmo(&proj).frame.axes[0];
            assert!((was.cross(now).z.abs() - x).abs() < 1e-5, "{local}");
        }
    }

    /// The active entity lands on the grid; the others keep their places
    /// around it.
    #[test]
    fn the_absolute_grid_takes_the_active_entity() {
        let proj = front();
        let mut s = one(Transform {
            pos: [0.13, 0.07, 0.0],
            ..Transform::default()
        });
        s.entities.push(Entity::new("other").at([1.0, 1.0, 1.0]));
        let at = proj
            .project(ops::world_position(&s, &[0]).unwrap())
            .unwrap();
        let to = at + Vec2::new(1.0 / proj.world_per_px(Vec3::ZERO, 1.0), 0.0);
        let mode = GizmoMode::Translate;
        let mut d = take(&s, &proj, mode, Handle::Axis(0), false, at).unwrap();
        let on = d.update(&proj, to, &GRID);
        assert_eq!(on[0].1.pos, [1.25, 0.07, 0.0]);
        assert_eq!(on[1].1.pos, [2.12, 1.0, 1.0]);
        let steps = d.update(&proj, to, &ON);
        assert_eq!(steps[0].1.pos, [1.13, 0.07, 0.0]);
    }

    /// The active entity's own number lands on a step, the others take the
    /// same factor; a mirrored one stays mirrored.
    #[test]
    fn a_scale_step_is_the_active_entitys() {
        let proj = front();
        let mut s = one(Transform {
            scale: [-1.3, 0.5, 1.0],
            ..Transform::default()
        });
        s.entities.push(Entity::new("other").at([1.0, 0.0, 0.0]));
        let o = proj.project(Vec3::ZERO).unwrap();
        let mut d = take(&s, &proj, GizmoMode::Scale, Handle::Uniform, false, o).unwrap();
        // 1 + 60 * 0.006 = 1.36: 1.768, 1.75 on a step.
        let on = d.update(&proj, o + Vec2::new(60.0, 0.0), &ON);
        assert_eq!(on[0].1.scale[0], -1.75);
        let f = 1.75 / 1.3;
        assert!((on[0].1.scale[1] - 0.5 * f).abs() < 1e-6);
        assert!((on[1].1.scale[0] - f).abs() < 1e-6);
        assert!((on[1].1.pos[0] - f).abs() < 1e-6, "about the pivot");
    }

    #[test]
    fn a_handle_seen_end_on_takes_no_drag() {
        let proj = front();
        let s = one(Transform::default());
        let o = proj.project(Vec3::ZERO).unwrap();
        let z = Handle::Axis(2);
        assert!(take(&s, &proj, GizmoMode::Translate, z, false, o).is_none());
    }
}
