//! A box turned about the world's Y axis (Physics 2.2, issue #181, ADR 0035
//! §17): [`Yaw`] is the turn a [`Solid`](super::Solid) carries, [`box_turn`]
//! reads it from an entity's matrix.
//!
//! A turn about Y is an isometry that keeps Y, so every query against a
//! turned box moves the query into the box's frame (four products per
//! point), runs the axis-aligned test there and turns the normal back. The
//! solid's `aabb` stays the box's **bounds** (today's bits): everything that
//! does not know about turns sees a superset, never a wrong shape.

use super::Aabb;
use crate::math::Vec3;
use crate::math3d::{Mat34, atan2, sqrt};

/// Tolerance of a "turned" box, in the unit of the axis' components: a turn
/// whose folded `|az|` is below it is an aligned box. `sin(π)` of the core's
/// polynomial is ~1e-6, not 0, so a quarter turn must not become a box
/// "yawed by 0.0001°" (it would leave the aligned path and move bits
/// everywhere). Also the bound of what `box_turn` calls vertical,
/// horizontal and perpendicular.
pub const YAW_EPS: f32 = 1e-4;

/// The turn of a box about Y: the unit XZ direction of its local X axis
/// (`ax`, `az`; its local Z axis is `(-az, ax)`) and its half extents along
/// both. Canonical: `ax > 0` and `-ax < az <= ax` (the angle lies in
/// (−45°, 45°], quarter turns folded by swapping the halves), so equal boxes
/// have equal bits. [`Yaw::NONE`] is an axis-aligned box.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Yaw {
    ax: f32,
    az: f32,
    half_x: f32,
    half_z: f32,
}

impl Yaw {
    /// An axis-aligned box: tested as before, bit for bit.
    pub const NONE: Yaw = Yaw {
        ax: 1.0,
        az: 0.0,
        half_x: 0.0,
        half_z: 0.0,
    };

    /// Is it aligned? An integer test (`az` is `±0.0`): no float compare.
    #[inline]
    pub fn is_none(&self) -> bool {
        self.az.to_bits() << 1 == 0
    }

    /// `(ax, az)`: the direction of the box's local X axis.
    #[inline]
    pub fn axis(&self) -> (f32, f32) {
        (self.ax, self.az)
    }

    /// `(half_x, half_z)`: the half extents along the local X and Z axes.
    #[inline]
    pub fn half(&self) -> (f32, f32) {
        (self.half_x, self.half_z)
    }

    /// The angle in radians, in the sense of `transform.rot.y` (local X goes
    /// to `(cos, 0, -sin)`). For tools: the core's `atan2` is ~5e-3 off.
    pub fn radians(&self) -> f32 {
        atan2(-self.az, self.ax)
    }

    /// A turn from the direction of the local X axis (not necessarily
    /// unit) and the half extents along the local axes, folded to the
    /// canonical form. [`Yaw::NONE`] when it is aligned (or has no length).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn new(ax: f32, az: f32, half_x: f32, half_z: f32) -> Yaw {
        Yaw::fold(ax, az, half_x, half_z).0
    }

    /// [`Yaw::new`] and the folded half extents `(half_x, half_z)` — the
    /// halves a quarter turn swaps, which `NONE` does not keep.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub(crate) fn fold(mut ax: f32, mut az: f32, mut hx: f32, mut hz: f32) -> (Yaw, f32, f32) {
        let len = sqrt(ax * ax + az * az);
        if len <= 0.0 {
            return (Yaw::NONE, hx, hz);
        }
        let inv = 1.0 / len;
        ax *= inv;
        az *= inv;
        if absf(az) > absf(ax) {
            (ax, az) = (az, -ax);
            core::mem::swap(&mut hx, &mut hz);
        }
        if ax < 0.0 {
            ax = -ax;
            az = -az;
        }
        if az < 0.0 && -az >= ax {
            // Exactly −45°: the same box as +45°.
            (ax, az) = (-az, ax);
            core::mem::swap(&mut hx, &mut hz);
        }
        if absf(az) <= YAW_EPS {
            return (Yaw::NONE, hx, hz);
        }
        (
            Yaw {
                ax,
                az,
                half_x: hx,
                half_z: hz,
            },
            hx,
            hz,
        )
    }

    /// A turn as stored in a baked record: the four floats as they are,
    /// `None` unless all are finite.
    #[allow(dead_code)] // used from slice 2 on
    pub(crate) fn from_raw(ax: f32, az: f32, half_x: f32, half_z: f32) -> Option<Yaw> {
        (ax.is_finite() && az.is_finite() && half_x.is_finite() && half_z.is_finite()).then_some(
            Yaw {
                ax,
                az,
                half_x,
                half_z,
            },
        )
    }

    /// `p` in the box's frame, whose XZ origin is `(cx, cz)`: Y is kept.
    #[inline]
    #[allow(dead_code)] // used from slice 2 on
    pub(crate) fn to_local(self, cx: f32, cz: f32, p: Vec3) -> Vec3 {
        let (dx, dz) = (p.x - cx, p.z - cz);
        Vec3::new(
            dx * self.ax + dz * self.az,
            p.y,
            -dx * self.az + dz * self.ax,
        )
    }

    /// A direction in the box's frame.
    #[inline]
    #[allow(dead_code)] // used from slice 2 on
    pub(crate) fn dir_to_local(&self, d: Vec3) -> Vec3 {
        Vec3::new(
            d.x * self.ax + d.z * self.az,
            d.y,
            -d.x * self.az + d.z * self.ax,
        )
    }

    /// A direction of the box's frame, back in the world.
    #[inline]
    #[allow(dead_code)] // used from slice 2 on
    pub(crate) fn dir_to_world(&self, l: Vec3) -> Vec3 {
        Vec3::new(
            l.x * self.ax - l.z * self.az,
            l.y,
            l.x * self.az + l.z * self.ax,
        )
    }

    /// The box in its own frame, centred on the XZ origin: `±half_x`,
    /// `±half_z`, and the bounds' Y range.
    #[inline]
    #[allow(dead_code)] // used from slice 2 on
    pub(crate) fn local_box(&self, bounds: &Aabb) -> Aabb {
        Aabb {
            min: Vec3::new(-self.half_x, bounds.min.y, -self.half_z),
            max: Vec3::new(self.half_x, bounds.max.y, self.half_z),
        }
    }

    /// The bounds' half extents on X and Z of a box with these halves.
    #[inline]
    pub(crate) fn bounds_half(&self) -> (f32, f32) {
        let a = absf(self.az);
        (
            self.ax * self.half_x + a * self.half_z,
            a * self.half_x + self.ax * self.half_z,
        )
    }
}

#[inline]
pub(crate) fn absf(v: f32) -> f32 {
    if v < 0.0 { -v } else { v }
}

/// What an entity's world matrix does to a box collider.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BoxTurn {
    /// A quarter turn or none: the bounding box is the box.
    Aligned,
    /// A turn about Y alone: exact (ADR 0035 §17).
    Yawed(Yaw),
    /// Pitch or roll: the box collides as its bounding box.
    Tilted,
    /// A turn under a non-uniform parent scale: the box collides as its
    /// bounding box.
    Sheared,
}

/// Classify the world matrix `m` of a box of local half extents `half`.
/// The Y column must be vertical and the X and Z columns horizontal and
/// perpendicular, each within [`YAW_EPS`] of its length; the halves of a
/// `Yawed` box are `half` times the columns' lengths (what the renderer
/// draws with the same matrix). A mirror (a negative scale) needs nothing:
/// the box is symmetric.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn box_turn(m: &Mat34, half: Vec3) -> BoxTurn {
    let m = &m.m;
    let len2 = |c: usize| m[0][c] * m[0][c] + m[1][c] * m[1][c] + m[2][c] * m[2][c];
    let (x2, y2, z2) = (len2(0), len2(1), len2(2));
    let e2 = YAW_EPS * YAW_EPS;
    let (lx2, lz2) = (
        m[0][0] * m[0][0] + m[2][0] * m[2][0],
        m[0][2] * m[0][2] + m[2][2] * m[2][2],
    );
    if y2 < 1e-24
        || lx2 < 1e-24
        || lz2 < 1e-24
        || m[1][0] * m[1][0] > e2 * x2
        || m[1][2] * m[1][2] > e2 * z2
        || m[0][1] * m[0][1] > e2 * y2
        || m[2][1] * m[2][1] > e2 * y2
    {
        return BoxTurn::Tilted;
    }
    let (lx, lz) = (sqrt(lx2), sqrt(lz2));
    if absf(m[0][0] * m[0][2] + m[2][0] * m[2][2]) > YAW_EPS * lx * lz {
        return BoxTurn::Sheared;
    }
    let yaw = Yaw::new(m[0][0] / lx, m[2][0] / lx, half.x * lx, half.z * lz);
    if yaw.is_none() {
        BoxTurn::Aligned
    } else {
        BoxTurn::Yawed(yaw)
    }
}
