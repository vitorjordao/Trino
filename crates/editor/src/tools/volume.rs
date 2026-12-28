//! A box, a ball, a capsule or a place in an entity's space: its lines in
//! the world, the dots that change it and what dragging one does (issue
//! #331, ADR 0102). A collider is one, and so is a schema's gizmo.
//!
//! Sizes are the file's, in the units of the space they are in; a drag and
//! its steps are the world's metres. A face goes and the one across from it
//! stays, or both go with `both`.

use trino_core::{Mat34, Vec3};

use super::handle::Along;
use super::snap::{Snap, moved};
use super::turn::{self, V3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// Its full size.
    Box([f32; 3]),
    Ball(f32),
    /// Along Y; the height has the caps in it.
    Capsule {
        radius: f32,
        height: f32,
    },
    /// No size: only where it is.
    Place,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    pub form: Form,
    pub center: [f32; 3],
    /// The space it is in: the entity's, with its scale or without.
    pub frame: Mat34,
}

/// What a dot changes: one end of an axis, or all of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Center,
    /// The face, or the cap, at this end (`true`: +) of an axis.
    Face(usize, bool),
    /// The radius, by its point at this end of an axis.
    Radius(usize, bool),
}

/// What the numbers may be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub size: (f32, f32),
    pub center: (f32, f32),
}

impl Limits {
    /// A collider's, as its fields in the Inspector have them.
    pub fn collider(form: Form) -> Limits {
        let most = match form {
            Form::Box(_) | Form::Place => f32::MAX,
            Form::Ball(_) | Form::Capsule { .. } => 100.0,
        };
        Limits {
            size: (0.01, most),
            center: (f32::MIN, f32::MAX),
        }
    }
}

/// `v` without the digits nobody asked for: a hundredth of a millimetre in
/// the world, where one unit is `unit` metres.
pub fn tidy(v: f64, unit: f64) -> f32 {
    let digits = 10f64.powi(5 + unit.max(1.0).log10().ceil() as i32);
    // (Never -0.0, which a file would show.)
    ((v * digits).round() / digits + 0.0) as f32
}

/// `v` in its limits, which reach as far as `was`: a number that was past
/// them is dragged from where it is, not from the limit.
pub fn held(v: f32, (lo, hi): (f32, f32), was: f32) -> f32 {
    v.max(lo.min(was)).min(hi.max(was))
}

pub const AXES: [Vec3; 3] = [
    Vec3::new(1.0, 0.0, 0.0),
    Vec3::new(0.0, 1.0, 0.0),
    Vec3::new(0.0, 0.0, 1.0),
];

fn vec(p: [f32; 3]) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

/// A circle of radius `r` around `at`, along `u` and `v`.
pub fn circle(at: Vec3, u: Vec3, v: Vec3, r: f32) -> impl Iterator<Item = [Vec3; 2]> {
    const N: i32 = 48;
    let p = move |i: i32| {
        let (s, c) = (i as f32 / N as f32 * std::f32::consts::TAU).sin_cos();
        at + u * (c * r) + v * (s * r)
    };
    (0..N).map(move |i| [p(i), p(i + 1)])
}

impl Volume {
    /// How far it reaches from its center along an axis, in its space, as it
    /// is drawn: whatever the sign of its numbers, and a capsule shorter than
    /// its caps is a ball.
    pub fn half(&self, axis: usize) -> f32 {
        match self.form {
            Form::Box(size) => size[axis].abs() * 0.5,
            Form::Ball(r) => r.abs(),
            Form::Capsule { radius, height } if axis == 1 => (height.abs() * 0.5).max(radius.abs()),
            Form::Capsule { radius, .. } => radius.abs(),
            Form::Place => 0.0,
        }
    }

    /// The way out of it to its end `plus` of an axis, in the world.
    pub fn out(&self, k: usize, plus: bool) -> Option<Vec3> {
        let (axis, _) = self.axis(k)?;
        Some(turn::vec3(axis) * if plus { 1.0 } else { -1.0 })
    }

    /// An axis of its space in the world: its direction, and how many metres
    /// one unit is. `None` where the space is flat.
    fn axis(&self, k: usize) -> Option<(V3, f64)> {
        let a = turn::column(&turn::linear(&self.frame), k);
        let unit = turn::len(a);
        (unit > 1e-6).then(|| (a.map(|v| v / unit), unit))
    }

    /// The dots it has. (Its center last: where two are under the mouse at
    /// the same distance, the first is meant.)
    pub fn parts(&self) -> Vec<Part> {
        let ends = |part: fn(usize, bool) -> Part, axes: &'static [usize]| {
            axes.iter()
                .flat_map(move |k| [part(*k, true), part(*k, false)])
        };
        let mut out: Vec<Part> = match self.form {
            Form::Box(_) => ends(Part::Face, &[0, 1, 2]).collect(),
            Form::Ball(_) => ends(Part::Radius, &[0, 1, 2]).collect(),
            Form::Capsule { .. } => ends(Part::Face, &[1])
                .chain(ends(Part::Radius, &[0, 2]))
                .collect(),
            Form::Place => Vec::new(),
        };
        out.retain(|p| match p {
            Part::Face(k, _) | Part::Radius(k, _) => self.axis(*k).is_some(),
            Part::Center => true,
        });
        out.push(Part::Center);
        out
    }

    /// Where a dot is in the world.
    pub fn at(&self, part: Part) -> Vec3 {
        let mut p = self.center;
        if let Part::Face(k, plus) | Part::Radius(k, plus) = part {
            p[k] += if plus { self.half(k) } else { -self.half(k) };
        }
        self.frame.transform_point(vec(p))
    }

    /// What a dot may move on: its axis, or for the center the `screen`'s
    /// plane.
    pub fn along(&self, part: Part, screen: Along) -> Along {
        match part {
            Part::Face(k, _) | Part::Radius(k, _) => match self.axis(k) {
                Some((a, _)) => Along::Line(turn::unit(turn::vec3(a))),
                None => screen,
            },
            Part::Center => screen,
        }
    }

    /// It with the dot at `part` taken to `to`. A face's new place takes
    /// steps, a radius is a whole number of them; `exact` (a vertex, a
    /// surface) takes none. It goes from what is drawn; a number it does not
    /// change is the file's, to the bit and whatever it is.
    pub fn dragged(
        &self,
        part: Part,
        to: Vec3,
        snap: &Snap,
        both: bool,
        limits: &Limits,
    ) -> Volume {
        let mut out = *self;
        match part {
            Part::Center => {
                if let Some(center) = self.moved(to, snap) {
                    let was = self.center;
                    out.center = std::array::from_fn(|k| held(center[k], limits.center, was[k]));
                }
            }
            Part::Face(k, plus) => {
                let Some((axis, unit)) = self.axis(k) else {
                    return out;
                };
                let sign = if plus { 1.0 } else { -1.0 };
                let from = self.at(part);
                let gone = snap.along(from, turn::dot(turn::between(from, to), axis), axis);
                let (was, center) = (2.0 * self.half(k), self.center[k]);
                let sides = if both { 2.0 } else { 1.0 };
                let size = tidy(f64::from(was) + sign * gone * sides / unit, unit);
                let mut size = held(size, limits.size, was);
                if let Form::Capsule { radius, .. } = self.form {
                    size = size.max(radius.abs() * 2.0);
                }
                if !both {
                    let shift = sign * (f64::from(size) - f64::from(was)) * 0.5;
                    let want = tidy(f64::from(center) + shift, unit);
                    out.center[k] = held(want, limits.center, center);
                    // The one across stays: where the center may go no
                    // further, nor may this one.
                    if out.center[k] != want {
                        let shift = f64::from(out.center[k]) - f64::from(center);
                        size = tidy(f64::from(was) + sign * shift * 2.0, unit);
                    }
                }
                if size == tidy(f64::from(was), unit) {
                    return *self;
                }
                match &mut out.form {
                    Form::Box(s) => s[k] = size,
                    Form::Capsule { height, .. } => *height = size,
                    _ => {}
                }
            }
            Part::Radius(k, plus) => {
                let Some((axis, unit)) = self.axis(k) else {
                    return out;
                };
                let sign = if plus { 1.0 } else { -1.0 };
                let r = sign * turn::dot(turn::between(self.at(Part::Center), to), axis);
                let r = tidy(f64::from(snap.length(r as f32)) / unit, unit);
                let was = self.half(k);
                let mut r = held(r, limits.size, was);
                // A capsule's caps stay whole. (One that is only its caps is
                // a ball, and grows as one.)
                if let Form::Capsule { height, .. } = self.form
                    && was <= height.abs() * 0.5
                {
                    r = r.min(height.abs() * 0.5);
                }
                if r == tidy(f64::from(was), unit) {
                    return *self;
                }
                match &mut out.form {
                    Form::Ball(radius) | Form::Capsule { radius, .. } => *radius = r,
                    _ => {}
                }
            }
        }
        out
    }

    /// Its center taken to `to`: in whole steps along the axes of its space,
    /// or on the world's grid.
    fn moved(&self, to: Vec3, snap: &Snap) -> Option<[f32; 3]> {
        let back = turn::inverse(&turn::linear(&self.frame))?;
        let from = self.at(Part::Center);
        let to = if snap.steps.grid {
            snap.position(from, to, &moved(from, to, AXES))
        } else {
            to
        };
        let gone = turn::between(from, to);
        // (What the sums leave of an axis it does not go along.)
        let least = 1e-6 * (1.0 + turn::len(gone));
        let gone = turn::apply(&back, gone);
        let mut out = self.center;
        for (k, v) in out.iter_mut().enumerate() {
            let (_, unit) = self.axis(k)?;
            let mut by = gone[k];
            if by.abs() * unit <= least {
                continue;
            }
            if !snap.steps.grid {
                by = f64::from(snap.length((by * unit) as f32)) / unit;
            }
            // (What does not move keeps its bits.)
            if by != 0.0 {
                *v = tidy(f64::from(*v) + by, unit);
            }
        }
        Some(out)
    }

    /// Its lines in the world.
    pub fn lines(&self) -> Vec<[Vec3; 2]> {
        let at = |p: Vec3| self.frame.transform_point(vec(self.center) + p);
        let [x, y, z] = AXES;
        let round =
            |up: f32, u: Vec3, v: Vec3, r: f32| circle(y * up, u, v, r).map(move |l| l.map(at));
        match self.form {
            Form::Box(size) => {
                let corner = |i: usize| {
                    let side = |a: usize| if i >> a & 1 == 1 { 0.5 } else { -0.5 };
                    at(Vec3::new(
                        size[0] * side(0),
                        size[1] * side(1),
                        size[2] * side(2),
                    ))
                };
                (0..8)
                    .flat_map(|i| (0..3).map(move |a| (i, i | 1 << a)))
                    .filter(|(i, j)| i != j)
                    .map(|(i, j)| [corner(i), corner(j)])
                    .collect()
            }
            Form::Ball(r) => round(0.0, x, y, r)
                .chain(round(0.0, y, z, r))
                .chain(round(0.0, z, x, r))
                .collect(),
            Form::Capsule { radius, .. } => {
                let r = radius.abs();
                let up = self.half(1) - r;
                let mut out: Vec<[Vec3; 2]> =
                    round(up, z, x, r).chain(round(-up, z, x, r)).collect();
                for side in [x, z] {
                    // (The half of each circle that is outside: the caps.)
                    let half = circle(Vec3::ZERO, side, y, r).collect::<Vec<_>>();
                    for (i, l) in half.iter().enumerate() {
                        let shift = y * if i < half.len() / 2 { up } else { -up };
                        out.push(l.map(|p| at(p + shift)));
                    }
                    for s in [side * r, side * -r] {
                        out.push([at(s + y * up), at(s - y * up)]);
                    }
                }
                out
            }
            Form::Place => {
                // (Its arms are of one length, whatever the scale.)
                let c = at(Vec3::ZERO);
                (0..3)
                    .filter_map(|k| Some(turn::vec3(self.axis(k)?.0) * 0.15))
                    .map(|arm| [c - arm, c + arm])
                    .collect()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::snap::Steps;
    use trino_scene::Transform;

    const OFF: Snap = Snap {
        on: false,
        steps: Steps {
            length: 0.25,
            angle: 15.0,
            scale: 0.05,
            grid: false,
        },
    };

    fn on(length: f32, grid: bool) -> Snap {
        let steps = Steps {
            length,
            grid,
            ..OFF.steps
        };
        Snap { on: true, steps }
    }

    /// Plain, turned, scaled unevenly, mirrored, and a turn under a scale.
    fn frames() -> Vec<Mat34> {
        let t = |pos: [f32; 3], rot: [f32; 3], scale: [f32; 3]| {
            Transform {
                pos,
                rot,
                scale,
                ..Transform::default()
            }
            .matrix()
        };
        vec![
            Mat34::IDENTITY,
            t([3.0, -1.0, 2.0], [20.0, 50.0, -10.0], [1.0; 3]),
            t([0.0, 2.0, 0.0], [0.0, 90.0, 0.0], [2.0, 0.5, 3.0]),
            t([1.0, 0.0, 0.0], [0.0, 30.0, 0.0], [-1.5, 1.0, 1.0]),
            t([0.0; 3], [0.0; 3], [2.0, 1.0, 1.0]).mul(&t([1.0; 3], [0.0, 45.0, 0.0], [1.0; 3])),
        ]
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        let d = a - b;
        d.dot(d).sqrt() < 2e-4
    }

    fn unit(v: &Volume, k: usize) -> (Vec3, f32) {
        let (a, unit) = v.axis(k).unwrap();
        (turn::vec3(a), unit as f32)
    }

    /// Under every frame: the face goes where it is taken, the one across
    /// from it and the other axes stay.
    #[test]
    fn a_face_goes_and_the_other_stays() {
        for frame in frames() {
            for form in [
                Form::Box([2.0, 1.0, 3.0]),
                Form::Capsule {
                    radius: 0.4,
                    height: 1.8,
                },
            ] {
                let v = Volume {
                    form,
                    center: [0.5, 1.0, -0.25],
                    frame,
                };
                for part in v.parts() {
                    let Part::Face(k, plus) = part else { continue };
                    let out = unit(&v, k).0 * if plus { 1.0 } else { -1.0 };
                    let to = v.at(part) + out * 0.7;
                    let d = v.dragged(part, to, &OFF, false, &Limits::collider(v.form));
                    assert!(near(d.at(part), to), "{part:?} of {v:?}");
                    let across = Part::Face(k, !plus);
                    assert!(near(d.at(across), v.at(across)), "{part:?} of {v:?}");
                    for j in (0..3).filter(|j| *j != k) {
                        assert_eq!((d.half(j), d.center[j]), (v.half(j), v.center[j]));
                    }
                    // Both at once: the center stays, to the bit.
                    let d = v.dragged(part, to, &OFF, true, &Limits::collider(v.form));
                    assert!(near(d.at(part), to), "{part:?} of {v:?}");
                    assert_eq!(d.center, v.center);
                }
            }
        }
    }

    #[test]
    fn a_radius_is_how_far_it_is_taken() {
        for frame in frames() {
            for form in [
                Form::Ball(0.5),
                Form::Capsule {
                    radius: 0.5,
                    height: 9.0,
                },
            ] {
                let v = Volume {
                    form,
                    center: [0.0, 1.0, 0.0],
                    frame,
                };
                for part in v.parts() {
                    let Part::Radius(k, plus) = part else {
                        continue;
                    };
                    let out = unit(&v, k).0 * if plus { 1.0 } else { -1.0 };
                    let to = v.at(part) + out * 0.7;
                    let d = v.dragged(part, to, &OFF, false, &Limits::collider(v.form));
                    assert!(near(d.at(part), to), "{part:?} of {v:?}");
                    assert_eq!(d.center, v.center);
                    // Past the center it is as small as it may be.
                    let past = v.at(Part::Center) - out;
                    let d = v.dragged(part, past, &OFF, false, &Limits::collider(v.form));
                    assert_eq!(d.half(k), 0.01);
                }
            }
        }
    }

    #[test]
    fn the_center_goes_with_the_mouse() {
        for frame in frames() {
            let v = Volume {
                form: Form::Box([1.0; 3]),
                center: [0.5, 1.0, -0.25],
                frame,
            };
            let to = v.at(Part::Center) + Vec3::new(0.3, -0.8, 1.1);
            let d = v.dragged(Part::Center, to, &OFF, false, &Limits::collider(v.form));
            assert!(near(d.at(Part::Center), to), "{v:?}");
            assert_eq!(d.form, v.form);
        }
    }

    /// Steps are metres of the world, whatever the scale, and the numbers
    /// that come out are ones a person would write.
    #[test]
    fn steps_are_the_worlds_metres() {
        let scaled = |s: [f32; 3]| {
            Transform {
                scale: s,
                ..Transform::default()
            }
            .matrix()
        };
        let mut v = Volume {
            form: Form::Box([1.0; 3]),
            center: [0.0; 3],
            frame: scaled([2.0, 1.0, 1.0]),
        };
        let face = Part::Face(0, true);
        let x = |x: f32| Vec3::new(x, 0.0, 0.0);
        // From 1 m by 0.33 m: one step of 0.25 m, 0.125 of its own units.
        let d = v.dragged(
            face,
            x(1.33),
            &on(0.25, false),
            false,
            &Limits::collider(v.form),
        );
        assert_eq!(d.form, Form::Box([1.125, 1.0, 1.0]));
        assert_eq!(d.center, [0.0625, 0.0, 0.0]);
        // On the grid of 0.4 m the face itself is at a multiple.
        let d = v.dragged(
            face,
            x(1.33),
            &on(0.4, true),
            false,
            &Limits::collider(v.form),
        );
        assert!(near(d.at(face), x(1.2)), "{d:?}");
        // A radius is so many steps long.
        v.form = Form::Ball(0.3);
        let side = Part::Radius(0, true);
        let d = v.dragged(
            side,
            x(1.33),
            &on(0.5, false),
            false,
            &Limits::collider(v.form),
        );
        assert_eq!(d.form, Form::Ball(0.75));
        // The center: steps from where it was, or the world's grid.
        v.center = [0.1, 0.0, 0.0];
        let to = Vec3::new(0.9, 0.3, 0.0);
        let d = v.dragged(
            Part::Center,
            to,
            &on(0.5, false),
            false,
            &Limits::collider(v.form),
        );
        assert_eq!(d.center, [0.35, 0.5, 0.0]);
        let d = v.dragged(
            Part::Center,
            to,
            &on(0.5, true),
            false,
            &Limits::collider(v.form),
        );
        assert_eq!(d.center, [0.5, 0.5, 0.0]);
        // What it does not move by a step keeps its bits, digits and all.
        v.center = [0.1, 0.0, 0.123_456_7];
        let to = v.at(Part::Center) + Vec3::new(0.8, 0.0, 0.1);
        let limits = Limits::collider(v.form);
        let d = v.dragged(Part::Center, to, &on(0.5, false), false, &limits);
        assert_eq!(d.center, [0.6, 0.0, 0.123_456_7]);
        // A tenth twelve times over is 1.2, and no digits are left over.
        v = Volume {
            form: Form::Box([0.1; 3]),
            center: [0.0; 3],
            frame: scaled([1.0; 3]),
        };
        let d = v.dragged(
            face,
            x(1.149),
            &on(0.1, false),
            true,
            &Limits::collider(v.form),
        );
        assert_eq!(d.form, Form::Box([2.3, 0.1, 0.1]));
    }

    /// To a hundredth of a millimetre in the world, also in a space where
    /// one unit is a kilometre; and no minus before a zero.
    #[test]
    fn numbers_have_no_digits_nobody_asked_for() {
        assert_eq!(tidy(1.234_567_89, 1.0), 1.23457);
        assert_eq!(tidy(1.234_567_89, 0.01), 1.23457);
        assert_eq!(tidy(0.001_234_567_89, 1000.0), 0.001_234_57);
        assert!(tidy(-1e-9, 1.0).is_sign_positive());
        let v = Volume {
            form: Form::Box([1.0; 3]),
            center: [0.0; 3],
            frame: Mat34::IDENTITY,
        };
        let to = Vec3::new(1.234_567_8, 0.0, 0.0);
        let limits = Limits::collider(v.form);
        let d = v.dragged(Part::Face(0, true), to, &OFF, false, &limits);
        assert_eq!(d.form, Form::Box([1.73457, 1.0, 1.0]));
    }

    #[test]
    fn numbers_stay_in_their_limits() {
        let limits = Limits {
            size: (0.5, 4.0),
            center: (-1.0, 1.0),
        };
        let v = Volume {
            form: Form::Box([2.0; 3]),
            center: [0.0; 3],
            frame: Mat34::IDENTITY,
        };
        let x = |x: f32| Vec3::new(x, 0.0, 0.0);
        let face = Part::Face(0, true);
        let small = v.dragged(face, x(-9.0), &OFF, false, &limits);
        assert_eq!(small.form, Form::Box([0.5, 2.0, 2.0]));
        assert!(near(small.at(Part::Face(0, false)), x(-1.0)));
        let large = v.dragged(face, x(9.0), &OFF, true, &limits);
        assert_eq!(large.form, Form::Box([4.0, 2.0, 2.0]));
        let far = v.dragged(Part::Center, x(9.0), &OFF, false, &limits);
        assert_eq!(far.center, [1.0, 0.0, 0.0]);
        // A round collider's stop where the Inspector's fields do.
        let ball = Volume {
            form: Form::Ball(1.0),
            ..v
        };
        let side = Part::Radius(0, true);
        let d = ball.dragged(side, x(500.0), &OFF, false, &Limits::collider(ball.form));
        assert_eq!(d.form, Form::Ball(100.0));
        // A capsule's caps stay whole.
        let v = Volume {
            form: Form::Capsule {
                radius: 0.5,
                height: 3.0,
            },
            ..v
        };
        let y = |y: f32| Vec3::new(0.0, y, 0.0);
        let d = v.dragged(Part::Face(1, true), y(-9.0), &OFF, true, &limits);
        assert_eq!(
            d.form,
            Form::Capsule {
                radius: 0.5,
                height: 1.0
            }
        );
        let d = v.dragged(Part::Radius(0, true), x(9.0), &OFF, true, &limits);
        assert_eq!(
            d.form,
            Form::Capsule {
                radius: 1.5,
                height: 3.0
            }
        );
    }

    const X: Vec3 = AXES[0];

    /// The face across from the one dragged stays, also where the center may
    /// go no further: the size stops with it.
    #[test]
    fn a_face_stops_where_the_center_does() {
        let limits = Limits {
            size: (0.0, 100.0),
            center: (-1.0, 1.0),
        };
        let v = Volume {
            form: Form::Box([2.0; 3]),
            center: [0.0; 3],
            frame: Mat34::IDENTITY,
        };
        for (plus, s) in [(true, 1.0), (false, -1.0)] {
            let face = Part::Face(0, plus);
            let d = v.dragged(face, X * (5.0 * s), &OFF, false, &limits);
            assert_eq!(d.form, Form::Box([4.0, 2.0, 2.0]));
            assert_eq!(d.center, [s, 0.0, 0.0]);
            // Its center past the limit already, it goes out no more, and
            // back in from where it is.
            let v = Volume {
                center: [1.5 * s, 0.0, 0.0],
                ..v
            };
            assert_eq!(v.dragged(face, X * (4.5 * s), &OFF, false, &limits), v);
            let d = v.dragged(face, X * (2.0 * s), &OFF, false, &limits);
            assert_eq!(d.form, Form::Box([1.5, 2.0, 2.0]));
            assert_eq!(d.center, [1.25 * s, 0.0, 0.0]);
        }
    }

    /// Past its limit or with more digits than a drag writes, a number that
    /// the drag does not change is the file's.
    #[test]
    fn what_a_drag_does_not_move_keeps_its_bits() {
        const LONG: f32 = 0.123_456_7;
        let limits = Limits {
            size: (0.0, 2.0),
            center: (-1.0, 1.0),
        };
        let v = Volume {
            form: Form::Box([LONG, 7.0, LONG]),
            center: [LONG, 5.0, LONG],
            frame: Mat34::IDENTITY,
        };
        let center = |by: Vec3, snap: &Snap| {
            let to = v.at(Part::Center) + by;
            let d = v.dragged(Part::Center, to, snap, false, &limits);
            assert_eq!(d.form, v.form);
            d.center
        };
        let up = AXES[1];
        assert_eq!(center(X * 0.5, &OFF), [0.62346, 5.0, LONG]);
        assert_eq!(center(X * 0.1, &on(0.5, false)), v.center);
        // The one past its limit: from where it is, and out no further.
        assert_eq!(center(up * -0.5, &OFF), [LONG, 4.5, LONG]);
        assert_eq!(center(up * 0.5, &OFF), v.center);
        // On the grid too: only what goes somewhere lands on it.
        assert_eq!(center(X * 0.6, &on(0.5, true)), [0.5, 5.0, LONG]);
        // A step not yet reached.
        for part in [Part::Face(0, true), Part::Face(2, false)] {
            let to = v.at(part) + (X + AXES[2]) * 0.1;
            let d = v.dragged(part, to, &on(0.5, false), false, &limits);
            assert_eq!(d, v);
        }
        let top = Part::Face(1, true);
        let d = v.dragged(top, v.at(top) - up * 0.5, &OFF, false, &limits);
        assert_eq!(d.form, Form::Box([LONG, 6.5, LONG]));
        assert_eq!(d.center, [LONG, 4.75, LONG]);
        let ball = Volume {
            form: Form::Ball(LONG),
            ..v
        };
        let side = Part::Radius(0, true);
        let to = ball.at(side) + up * 0.5;
        assert_eq!(ball.dragged(side, to, &OFF, false, &limits), ball);
    }

    /// Numbers nobody should have written go from what they draw: no jump,
    /// and the ones the drag does not change stay as they are.
    #[test]
    fn odd_numbers_go_from_what_they_draw() {
        let capsule = |radius: f32, height: f32| Form::Capsule { radius, height };
        let (side, cap) = (Part::Radius(0, true), Part::Face(1, true));
        let face = Part::Face(0, true);
        // The form, its dot and how far that goes; then the form and how far
        // its center went.
        for (form, part, by, want, center) in [
            (Form::Ball(-2.0), side, 0.1, Form::Ball(2.1), 0.0),
            (Form::Ball(-2.0), side, 0.0, Form::Ball(-2.0), 0.0),
            (Form::Ball(0.0), side, 0.1, Form::Ball(0.1), 0.0),
            (Form::Ball(150.0), side, -0.5, Form::Ball(149.5), 0.0),
            (Form::Ball(150.0), side, 0.5, Form::Ball(150.0), 0.0),
            (
                Form::Box([-1.0, -3.0, 0.0]),
                face,
                0.1,
                Form::Box([1.1, -3.0, 0.0]),
                0.05,
            ),
            (capsule(-0.5, -4.0), side, 0.1, capsule(0.6, -4.0), 0.0),
            (capsule(-0.5, -4.0), cap, 0.1, capsule(-0.5, 4.1), 0.05),
            // Shorter than its caps it is a ball: that is its height too.
            (capsule(1.0, 0.5), side, 0.1, capsule(1.1, 0.5), 0.0),
            (capsule(1.0, 0.5), side, -0.1, capsule(0.9, 0.5), 0.0),
            (capsule(1.0, 0.5), cap, 0.1, capsule(1.0, 2.1), 0.05),
            (capsule(1.0, 0.5), cap, -0.1, capsule(1.0, 0.5), 0.0),
        ] {
            let v = Volume {
                form,
                center: [0.0; 3],
                frame: Mat34::IDENTITY,
            };
            let (Part::Face(k, _) | Part::Radius(k, _)) = part else {
                panic!()
            };
            let at = v.at(part);
            let to = at + AXES[k] * by;
            let d = v.dragged(part, to, &OFF, false, &Limits::collider(form));
            let mut middle = [0.0; 3];
            middle[k] = center;
            assert_eq!((d.form, d.center), (want, middle), "{form:?} {part:?}");
            // The dot is out on its side, where the lines are.
            let far = v.lines().into_iter().flatten().map(|p| p.dot(AXES[k]));
            let far = far.fold(0.0, f32::max);
            assert!((at.dot(AXES[k]) - far).abs() < 1e-4, "{form:?} {part:?}");
        }
    }

    /// A space with no depth has no dots along it, and no NaN.
    #[test]
    fn a_flat_space_has_no_dots_along_it() {
        let v = Volume {
            form: Form::Box([1.0; 3]),
            center: [0.0; 3],
            frame: Transform {
                scale: [1.0, 0.0, 1.0],
                ..Transform::default()
            }
            .matrix(),
        };
        let parts = v.parts();
        assert_eq!(parts.len(), 5);
        assert!(!parts.contains(&Part::Face(1, true)));
        for part in parts.into_iter().chain([Part::Face(1, true)]) {
            let to = Vec3::new(1.0, 2.0, 3.0);
            let d = v.dragged(part, to, &OFF, false, &Limits::collider(v.form));
            assert!(d.center.iter().all(|v| v.is_finite()));
        }
    }

    /// The lines pass through the dots, for each form under each frame.
    #[test]
    fn the_lines_go_through_the_dots() {
        for frame in frames() {
            for form in [
                Form::Ball(0.7),
                Form::Capsule {
                    radius: 0.4,
                    height: 2.0,
                },
            ] {
                let v = Volume {
                    form,
                    center: [0.5, 0.0, 1.0],
                    frame,
                };
                let ends: Vec<Vec3> = v.lines().into_iter().flatten().collect();
                for part in v.parts().into_iter().filter(|p| *p != Part::Center) {
                    // (A capsule's widest is a line between its two rings.)
                    let at = v.at(part);
                    let on = v.lines().iter().any(|[a, b]| {
                        let (ab, ap) = (*b - *a, at - *a);
                        let t = (ap.dot(ab) / ab.dot(ab).max(1e-12)).clamp(0.0, 1.0);
                        near(*a + ab * t, at)
                    });
                    assert!(on, "{part:?} of {v:?} ({} ends)", ends.len());
                }
            }
        }
        // Twelve edges of a box, each corner three times.
        let v = Volume {
            form: Form::Box([2.0, 4.0, 6.0]),
            center: [1.0, 0.0, 0.0],
            frame: Mat34::IDENTITY,
        };
        assert_eq!(v.lines().len(), 12);
        for p in v.lines().into_iter().flatten() {
            assert_eq!([(p.x - 1.0).abs(), p.y.abs(), p.z.abs()], [1.0, 2.0, 3.0]);
        }
    }
}
