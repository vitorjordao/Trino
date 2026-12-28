//! Snapping, in one place: the transform tools, and any handle that puts a
//! point, an angle or a size ([`super::handle`]), ask [`Snap`].
//!
//! The steps are the session's. They start as the project's, which
//! `assets/editor.ron` keeps for everyone who opens it (ADR 0101 §2):
//!
//! ```ron
//! (version: 1, snap: (move: 0.5, angle: 45.0, scale: 0.1, grid: true))
//! ```
//!
//! What the file does not say is the engine's ([`Steps::default`]). It is
//! the editor's alone: nothing bakes it, no game reads it.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use trino_core::Vec3;

/// The project's editor settings, under its root.
pub const FILE: &str = "assets/editor.ron";
const VERSION: u32 = 1;

/// How far each kind of drag goes at a time.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Steps {
    /// Positions and sizes, metres.
    #[serde(rename = "move")]
    pub length: f32,
    /// Degrees.
    pub angle: f32,
    pub scale: f32,
    /// Positions land on multiples of the step from the world's origin, not
    /// from where the drag began.
    pub grid: bool,
}

impl Default for Steps {
    fn default() -> Self {
        Steps {
            length: 0.25,
            angle: 15.0,
            scale: 0.05,
            grid: false,
        }
    }
}

/// What a step may be: (smallest, largest), for the file and its fields.
pub const LENGTH_RANGE: (f32, f32) = (0.001, 1000.0);
pub const ANGLE_RANGE: (f32, f32) = (0.1, 180.0);
pub const SCALE_RANGE: (f32, f32) = (0.001, 10.0);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    #[serde(default)]
    snap: Steps,
}

impl Steps {
    /// `0.25 m / 15° / 0.05`.
    pub fn text(&self) -> String {
        format!("{} m / {}° / {}", self.length, self.angle, self.scale)
    }

    pub fn path(root: &Path) -> PathBuf {
        root.join(FILE)
    }

    pub fn parse(text: &str) -> Result<Steps, String> {
        let file: File = ron::from_str(text).map_err(|e| format!("{FILE}: {e}"))?;
        if file.version != VERSION {
            return Err(format!(
                "{FILE}: version {} (this editor reads {VERSION})",
                file.version
            ));
        }
        let s = file.snap;
        for (name, v, (lo, hi)) in [
            ("move", s.length, LENGTH_RANGE),
            ("angle", s.angle, ANGLE_RANGE),
            ("scale", s.scale, SCALE_RANGE),
        ] {
            // (A NaN is in no range.)
            if !(lo..=hi).contains(&v) {
                return Err(format!("{FILE}: snap {name} {v} is not in {lo}..={hi}"));
            }
        }
        Ok(s)
    }

    pub fn to_ron(self) -> String {
        format!(
            "(version: {VERSION}, snap: (move: {:?}, angle: {:?}, scale: {:?}, grid: {}))\n",
            self.length, self.angle, self.scale, self.grid
        )
    }
}

/// Snapping as a drag sees it: on or off, and its steps.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Snap {
    pub on: bool,
    pub steps: Steps,
}

/// The multiple of `step` nearest `v`. (In 64 bits and from the step's
/// decimal digits: a tenth taken twelve times is 1.2, as a file writes it.)
fn multiple(v: f64, step: f32) -> f64 {
    let step = step.to_string().parse::<f64>().unwrap_or(0.0);
    if step <= 0.0 || !v.is_finite() {
        return v;
    }
    // (Never -0.0, which a file would show.)
    (v / step).round() * step + 0.0
}

/// The ones of `axes` on which `to` is not where `from` is. The others are
/// not dragged, and [`Snap::position`] would put them on the grid too: a view
/// along an axis moves nothing along it.
pub fn moved(from: Vec3, to: Vec3, axes: impl IntoIterator<Item = Vec3>) -> Vec<Vec3> {
    let by = to - from;
    axes.into_iter().filter(|a| a.dot(by) != 0.0).collect()
}

impl Snap {
    fn to(&self, v: f32, step: f32) -> f32 {
        if self.on {
            multiple(f64::from(v), step) as f32
        } else {
            v
        }
    }

    /// A size, a radius or a distance.
    pub fn length(&self, v: f32) -> f32 {
        self.to(v, self.steps.length)
    }

    /// Degrees.
    pub fn angle(&self, deg: f32) -> f32 {
        self.to(deg, self.steps.angle)
    }

    pub fn scale(&self, v: f32) -> f32 {
        self.to(v, self.steps.scale)
    }

    /// How far a point goes from `from` along the unit vector `axis` when it
    /// is taken `by` metres: the one axis of [`Snap::position`].
    pub fn along(&self, from: Vec3, by: f64, axis: [f64; 3]) -> f64 {
        let step = self.steps.length;
        if !self.on {
            return by;
        }
        if !self.steps.grid {
            return multiple(by, step);
        }
        let start =
            f64::from(from.x) * axis[0] + f64::from(from.y) * axis[1] + f64::from(from.z) * axis[2];
        multiple(start + by, step) - start
    }

    /// Where a point dragged from `from` to `to` along `axes` lands: a whole
    /// number of steps away along each, or, with [`Steps::grid`], on a
    /// multiple of the step along each, measured from the world's origin.
    /// What is not along one of `axes` stays as it was at `from`. The axes
    /// are unit vectors, square to one another; off, it is `to`.
    pub fn position(&self, from: Vec3, to: Vec3, axes: &[Vec3]) -> Vec3 {
        if !self.on {
            return to;
        }
        let d = |v: Vec3| [f64::from(v.x), f64::from(v.y), f64::from(v.z)];
        let (from64, to64) = (d(from), d(to));
        let mut out = from64;
        for a in axes {
            let a = d(*a);
            let dot = |p: [f64; 3]| p[0] * a[0] + p[1] * a[1] + p[2] * a[2];
            let by = self.along(from, dot(to64) - dot(from64), a);
            for (o, a) in out.iter_mut().zip(a) {
                *o += a * by;
            }
        }
        Vec3::new(out[0] as f32, out[1] as f32, out[2] as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
    const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
    const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

    fn snap(length: f32, grid: bool) -> Snap {
        Snap {
            on: true,
            steps: Steps {
                length,
                grid,
                ..Steps::default()
            },
        }
    }

    /// On the grid a drag along the ground leaves a height off it alone.
    #[test]
    fn an_axis_not_dragged_along_is_left_out() {
        let (from, to) = (Vec3::new(0.1, 0.3, 0.1), Vec3::new(0.9, 0.3, 0.2));
        let axes = moved(from, to, [X, Y, Z]);
        assert_eq!(axes, [X, Z]);
        let at = snap(0.5, true).position(from, to, &axes);
        assert_eq!((at.x, at.y, at.z), (1.0, 0.3, 0.0));
    }

    #[test]
    fn sizes_angles_and_scales_take_whole_steps() {
        let s = snap(0.1, false);
        // As a file writes it, however many steps.
        assert_eq!(s.length(1.23), 1.2);
        assert_eq!(s.length(99.96), 100.0);
        assert_eq!(s.length(0.3), 0.3);
        assert_eq!(s.angle(52.0), 45.0);
        assert_eq!(s.scale(1.13), 1.15);
        for v in [s.length(-0.04), s.angle(-3.0), s.scale(-0.0)] {
            assert!(v == 0.0 && v.is_sign_positive(), "{v:?}");
        }
        let off = Snap { on: false, ..s };
        assert_eq!((off.length(1.23), off.angle(52.0)), (1.23, 52.0));
        assert_eq!(off.scale(1.13), 1.13);
    }

    /// Relative: whole steps from where it was. Absolute: a multiple of the
    /// step in the world, whatever it was at. Only along the axes dragged.
    #[test]
    fn positions_take_steps_from_their_start_or_from_the_worlds_origin() {
        let from = Vec3::new(0.13, 2.07, -1.4);
        let to = Vec3::new(1.2, 2.5, -1.0);
        let rel = snap(0.25, false).position(from, to, &[X]);
        assert_eq!(rel, Vec3::new(1.13, 2.07, -1.4));
        let abs = snap(0.25, true).position(from, to, &[X]);
        assert_eq!(abs, Vec3::new(1.25, 2.07, -1.4));
        let plane = snap(0.5, true).position(from, to, &[Z, X]);
        assert_eq!(plane, Vec3::new(1.0, 2.07, -1.0));
        let free = snap(0.5, true).position(from, to, &[X, Y, Z]);
        assert_eq!(free, Vec3::new(1.0, 2.5, -1.0));
        let off = Snap::default().position(from, to, &[X]);
        assert_eq!(off, to);
    }

    /// Along a turned axis the grid is the world's, turned to it.
    #[test]
    fn a_turned_axis_has_its_own_multiples() {
        let a = Vec3::new(0.6, 0.0, 0.8);
        let from = Vec3::new(1.0, 0.0, 0.0);
        let p = snap(0.5, true).position(from, from + a * 0.7, &[a]);
        // 0.6 along it at the start, 1.3 where the drag is: 1.5.
        assert!((p.dot(a) - 1.5).abs() < 1e-6, "{p:?}");
        let across = Vec3::new(0.8, 0.0, -0.6);
        assert!((p.dot(across) - from.dot(across)).abs() < 1e-6);
    }

    #[test]
    fn the_projects_file_says_what_differs_and_refuses_nonsense() {
        let s = Steps::parse("(version: 1, snap: (move: 0.5, grid: true))").unwrap();
        assert_eq!((s.length, s.grid), (0.5, true));
        assert_eq!((s.angle, s.scale), (15.0, 0.05), "the engine's");
        assert_eq!(Steps::parse("(version: 1)").unwrap(), Steps::default());
        let odd = Steps {
            length: 0.1,
            angle: 22.5,
            scale: 0.3,
            grid: true,
        };
        assert_eq!(Steps::parse(&odd.to_ron()).unwrap(), odd);
        for (bad, says) in [
            ("(version: 2)", "version 2"),
            ("(version: 1, snap: (move: 0.0))", "snap move 0"),
            ("(version: 1, snap: (angle: NaN))", "snap angle NaN"),
            ("(version: 1, snap: (scale: -1.0))", "snap scale -1"),
            ("(version: 1, snap: (step: 1.0))", "step"),
            ("nonsense", FILE),
        ] {
            let e = Steps::parse(bad).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }
}
