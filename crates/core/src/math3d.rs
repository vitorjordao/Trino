//! 3D math for the software transform & lighting pipeline (Fase 7).
//!
//! `no_std` has no `sin`/`cos`/`sqrt`, so this module ships small
//! polynomial/Newton approximations instead of libm. They are plain f32
//! arithmetic — identical results on PC, N64 and 3DS — and accurate to
//! ~1e-4, far beyond what a 320x240 raster can show.

use crate::math::Vec3;

/// sin(x) for any x (radians). Range-reduced Bhaskara-style minimax.
pub fn sin(x: f32) -> f32 {
    use core::f32::consts::{PI, TAU};
    // Reduce to [-PI, PI].
    let mut r = x % TAU;
    if r > PI {
        r -= TAU;
    } else if r < -PI {
        r += TAU;
    }
    // Parabolic approximation refined with a quartic term (max error
    // 1.09e-3 over the range, measured on a 360 000-angle sweep; the
    // `(sin, cos)` pair is up to 1.0e-3 off unit length; see
    // docs/adr/0035-physics-2.md §17).
    const B: f32 = 4.0 / PI;
    const C: f32 = -4.0 / (PI * PI);
    let y = B * r + C * r * if r < 0.0 { -r } else { r };
    const P: f32 = 0.225;
    P * (y * if y < 0.0 { -y } else { y } - y) + y
}

pub fn cos(x: f32) -> f32 {
    sin(x + core::f32::consts::FRAC_PI_2)
}

/// atan2(y, x) in (-PI, PI], octant-reduced polynomial (max error ~5e-3 —
/// far below what a yaw-from-direction needs at console resolutions).
/// Every 3D game needs it for "face where I'm walking"; keeping it here
/// keeps games deterministic across PC/N64/3DS like the rest of the module.
pub fn atan2(y: f32, x: f32) -> f32 {
    use core::f32::consts::{FRAC_PI_2, PI};
    let abs = |v: f32| if v < 0.0 { -v } else { v };
    let (ax, ay) = (abs(x), abs(y));
    if ax == 0.0 && ay == 0.0 {
        return 0.0;
    }
    let a = if ax >= ay { ay / ax } else { ax / ay };
    let s = a * a;
    let mut r = ((-0.046_496_474 * s + 0.159_314_22) * s - 0.327_622_76) * s * a + a;
    if ay > ax {
        r = FRAC_PI_2 - r;
    }
    if x < 0.0 {
        r = PI - r;
    }
    if y < 0.0 { -r } else { r }
}

/// `x as i32` (saturating; NaN → 0) decided on the float's bits: in range
/// it is one plain truncation. Rust's `as` compiles to floating-point
/// compares and branches around the truncation, which cost the N64 about
/// 70 cycles per conversion (measured in ares); integer tests on the bits
/// cost a few. Bit-identical to `as` for every input.
#[inline]
pub fn to_i32(x: f32) -> i32 {
    let b = x.to_bits();
    // |x| < 2^31: the exponent field is below 127 + 31.
    if (b >> 23) & 0xFF < 127 + 31 {
        // SAFETY: finite and |x| < 2^31, so the truncation fits an i32.
        unsafe { x.to_int_unchecked::<i32>() }
    } else if b & 0x7FFF_FFFF > 0x7F80_0000 {
        0
    } else if b >> 31 != 0 {
        i32::MIN
    } else {
        i32::MAX
    }
}

/// sqrt via one reciprocal-sqrt bit trick + two Newton iterations.
pub fn sqrt(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let i = 0x5f37_59df_u32.wrapping_sub(x.to_bits() >> 1);
    let mut y = f32::from_bits(i); // ~1/sqrt(x)
    y *= 1.5 - 0.5 * x * y * y;
    y *= 1.5 - 0.5 * x * y * y;
    x * y // x * 1/sqrt(x) = sqrt(x)
}

impl Vec3 {
    #[inline]
    pub fn dot(self, rhs: Vec3) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z
    }

    #[inline]
    pub fn cross(self, rhs: Vec3) -> Vec3 {
        Vec3::new(
            self.y * rhs.z - self.z * rhs.y,
            self.z * rhs.x - self.x * rhs.z,
            self.x * rhs.y - self.y * rhs.x,
        )
    }

    pub fn normalized(self) -> Vec3 {
        let len = sqrt(self.dot(self));
        if len < 1e-6 {
            return Vec3::ZERO;
        }
        self * (1.0 / len)
    }
}

/// Row-major affine transform (rotation/scale/translation; no projection —
/// perspective happens in the render3d projection step).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Mat34 {
    pub m: [[f32; 4]; 3],
}

impl Mat34 {
    pub const IDENTITY: Mat34 = Mat34 {
        m: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    };

    /// Model matrix from Euler XYZ rotation (radians), scale and translation
    /// (applied in that order).
    pub fn from_rotation_scale_translation(rot: Vec3, scale: Vec3, pos: Vec3) -> Mat34 {
        // Most draws leave some axes unrotated (blocks all three, coins and
        // boars all but yaw): skip the software sin/cos there. `+0.0` only,
        // where sin and cos return exactly 0 and 1 (pinned by a test), so
        // the matrix is bit-identical.
        let sin_cos = |a: f32| {
            if a.to_bits() == 0 {
                (0.0, 1.0)
            } else {
                (sin(a), cos(a))
            }
        };
        let (sx, cx) = sin_cos(rot.x);
        let (sy, cy) = sin_cos(rot.y);
        let (sz, cz) = sin_cos(rot.z);
        // R = Rz * Ry * Rx, then columns scaled.
        let r = [
            [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
            [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
            [-sy, cy * sx, cy * cx],
        ];
        Mat34 {
            m: [
                [
                    r[0][0] * scale.x,
                    r[0][1] * scale.y,
                    r[0][2] * scale.z,
                    pos.x,
                ],
                [
                    r[1][0] * scale.x,
                    r[1][1] * scale.y,
                    r[1][2] * scale.z,
                    pos.y,
                ],
                [
                    r[2][0] * scale.x,
                    r[2][1] * scale.y,
                    r[2][2] * scale.z,
                    pos.z,
                ],
            ],
        }
    }

    /// View matrix: world -> camera space (left-handed world: +X right,
    /// +Y up, +Z forward). +Z is in front of the camera; looking down world
    /// +Z with +Y up puts world +X on +X view (screen right).
    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Mat34 {
        let f = (target - eye).normalized(); // forward
        let r = up.cross(f).normalized(); // right
        let u = f.cross(r); // true up
        Mat34 {
            m: [
                [r.x, r.y, r.z, -r.dot(eye)],
                [u.x, u.y, u.z, -u.dot(eye)],
                [f.x, f.y, f.z, -f.dot(eye)],
            ],
        }
    }

    #[inline]
    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        Vec3::new(
            self.m[0][0] * p.x + self.m[0][1] * p.y + self.m[0][2] * p.z + self.m[0][3],
            self.m[1][0] * p.x + self.m[1][1] * p.y + self.m[1][2] * p.z + self.m[1][3],
            self.m[2][0] * p.x + self.m[2][1] * p.y + self.m[2][2] * p.z + self.m[2][3],
        )
    }

    /// Rotate a direction (ignores translation). Correct for
    /// rotation+uniform-scale matrices (normals get re-normalized anyway).
    #[inline]
    pub fn transform_dir(&self, d: Vec3) -> Vec3 {
        Vec3::new(
            self.m[0][0] * d.x + self.m[0][1] * d.y + self.m[0][2] * d.z,
            self.m[1][0] * d.x + self.m[1][1] * d.y + self.m[1][2] * d.z,
            self.m[2][0] * d.x + self.m[2][1] * d.y + self.m[2][2] * d.z,
        )
    }

    /// The three axes as this matrix places them.
    fn axes(&self) -> [Vec3; 3] {
        [0, 1, 2].map(|c| Vec3::new(self.m[0][c], self.m[1][c], self.m[2][c]))
    }

    /// Which way its axes point, one unit each: how far it turns things, with
    /// no word of how it scales them (ADR 0107: what a particle effect and a
    /// camera go by).
    ///
    /// - One flattened by a scale of 0 stands square to the other two.
    /// - A mirror is a scale too, and is taken away. A matrix says that it
    ///   mirrors but not along what: it is read as along X or along Y, the one
    ///   that leaves the least turn, and X where they are even. (Mirrored along
    ///   Z is, number by number, mirrored along X and turned around.)
    pub(crate) fn turned_axes(&self) -> [Vec3; 3] {
        const OWN: [Vec3; 3] = [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        ];
        let mut a = self.axes().map(Vec3::normalized);
        // (Twice around: with one axis left, the first may have to wait for
        // the last.)
        for i in [0, 1, 2, 0, 1, 2] {
            if a[i] != Vec3::ZERO {
                continue;
            }
            let (b, c) = (a[(i + 1) % 3], a[(i + 2) % 3]);
            a[i] = if b != Vec3::ZERO && c != Vec3::ZERO {
                b.cross(c).normalized()
            } else {
                OWN[i].project_on_plane(b + c).normalized()
            };
        }
        let [x, y, z] = a;
        if x.cross(y).dot(z) < 0.0 {
            // (Straight down it is Y's: a scale of -1 on all three keeps up up.)
            if y.y < x.x - 0.01 || y.y < -0.99 {
                a[1] = y * -1.0;
            } else {
                a[0] = x * -1.0;
            }
        }
        a
    }

    /// What undoes this matrix (the identity for one that flattens).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn inverse(&self) -> Mat34 {
        let a = &self.m;
        let c00 = a[1][1] * a[2][2] - a[1][2] * a[2][1];
        let c01 = a[0][2] * a[2][1] - a[0][1] * a[2][2];
        let c02 = a[0][1] * a[1][2] - a[0][2] * a[1][1];
        let c10 = a[1][2] * a[2][0] - a[1][0] * a[2][2];
        let c11 = a[0][0] * a[2][2] - a[0][2] * a[2][0];
        let c12 = a[0][2] * a[1][0] - a[0][0] * a[1][2];
        let c20 = a[1][0] * a[2][1] - a[1][1] * a[2][0];
        let c21 = a[0][1] * a[2][0] - a[0][0] * a[2][1];
        let c22 = a[0][0] * a[1][1] - a[0][1] * a[1][0];
        let det = a[0][0] * c00 + a[0][1] * c10 + a[0][2] * c20;
        if crate::scalar::abs(det) < 1e-20 {
            return Mat34::IDENTITY;
        }
        let inv = 1.0 / det;
        let r = [
            [c00 * inv, c01 * inv, c02 * inv],
            [c10 * inv, c11 * inv, c12 * inv],
            [c20 * inv, c21 * inv, c22 * inv],
        ];
        let (tx, ty, tz) = (a[0][3], a[1][3], a[2][3]);
        Mat34 {
            m: [
                [
                    r[0][0],
                    r[0][1],
                    r[0][2],
                    -(r[0][0] * tx + r[0][1] * ty + r[0][2] * tz),
                ],
                [
                    r[1][0],
                    r[1][1],
                    r[1][2],
                    -(r[1][0] * tx + r[1][1] * ty + r[1][2] * tz),
                ],
                [
                    r[2][0],
                    r[2][1],
                    r[2][2],
                    -(r[2][0] * tx + r[2][1] * ty + r[2][2] * tz),
                ],
            ],
        }
    }

    /// Whether this matrix mirrors (a negative determinant: a scale negative
    /// on one axis, or on all three): what is drawn with it has its triangles
    /// wound the other way. One that flattens (determinant 0) doesn't.
    pub fn mirrors(&self) -> bool {
        let [x, y, z] = self.axes();
        x.cross(y).dot(z) < 0.0
    }

    /// How far apart two squared axis lengths may be over the largest, and the
    /// cosine two axes may have between them, and still be a rotation's.
    /// The core's `sin`/`cos` leave up to 0.004 in one rotation, more in a
    /// hierarchy's product; 0.02 is 1 % of a scale and a degree of lean.
    const SHAPE_TOLERANCE: f32 = 0.02;

    /// Whether the axes stay at right angles, to within what the core's
    /// `sin`/`cos` leave of a rotation (no shear, no axis flattened).
    pub fn is_orthogonal(&self) -> bool {
        let [x, y, z] = self.axes();
        let (a, b, c) = (x.dot(x), y.dot(y), z.dot(z));
        // Each pair by its own two lengths: by the longest axis, a long box
        // could lean on its short side as far as it liked.
        const TOL2: f32 = Mat34::SHAPE_TOLERANCE * Mat34::SHAPE_TOLERANCE;
        let square = |dot: f32, a: f32, b: f32| dot * dot <= TOL2 * a * b;
        a.min(b).min(c) > 0.0
            && square(x.dot(y), a, b)
            && square(x.dot(z), a, c)
            && square(y.dot(z), b, c)
    }

    /// At least as far as this matrix takes a point one unit from the origin
    /// (its translation aside): what a bounding sphere's radius multiplies by
    /// under any matrix. The longest axis where the axes are at right angles;
    /// one that leans can reach past all three, and gets the root of the sum
    /// of their squares (up to 1.73 times too far).
    pub fn max_stretch(&self) -> f32 {
        let s = self.axis_scales_sq();
        if self.is_orthogonal() {
            sqrt(s.x.max(s.y).max(s.z))
        } else {
            sqrt(s.x + s.y + s.z)
        }
    }

    /// Whether this matrix keeps shapes: a rotation, a scale equal on every
    /// axis and perhaps a mirror. [`transform_dir`](Self::transform_dir) then
    /// turns normals right; under any other they need
    /// [`transform_normal`](Self::transform_normal).
    pub fn is_uniform(&self) -> bool {
        let s = self.axis_scales_sq();
        let tol = s.x.max(s.y).max(s.z) * Self::SHAPE_TOLERANCE;
        self.is_orthogonal() && (s.x - s.y).abs() <= tol && (s.x - s.z).abs() <= tol
    }

    /// A surface's normal under this matrix: along the inverse transpose, so
    /// it stays square to the surface whatever the scale, shear or mirror, and
    /// as long as [`transform_dir`](Self::transform_dir) would leave it (the
    /// weight it has where joints blend). Under a matrix that
    /// [`is_uniform`](Self::is_uniform) the two agree.
    ///
    /// Computed from the cofactors (the determinant times the inverse
    /// transpose), which also answer for a matrix that flattens.
    pub fn transform_normal(&self, n: Vec3) -> Vec3 {
        self.normal_map().apply(n)
    }

    /// [`transform_normal`](Self::transform_normal) for many normals: the
    /// cofactors worked out once.
    pub fn normal_map(&self) -> NormalMap {
        let [x, y, z] = self.axes();
        let cofactors = [y.cross(z), z.cross(x), x.cross(y)];
        NormalMap {
            matrix: *self,
            cofactors,
            mirrors: cofactors[2].dot(z) < 0.0,
        }
    }

    /// self * rhs (apply rhs first).
    pub fn mul(&self, rhs: &Mat34) -> Mat34 {
        let mut out = [[0.0f32; 4]; 3];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = self.m[i][0] * rhs.m[0][j]
                    + self.m[i][1] * rhs.m[1][j]
                    + self.m[i][2] * rhs.m[2][j]
                    + if j == 3 { self.m[i][3] } else { 0.0 };
            }
        }
        Mat34 { m: out }
    }
}

/// How a matrix turns normals ([`Mat34::normal_map`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct NormalMap {
    matrix: Mat34,
    cofactors: [Vec3; 3],
    mirrors: bool,
}

impl NormalMap {
    /// [`Mat34::transform_normal`] of `n`.
    #[inline]
    pub fn apply(&self, n: Vec3) -> Vec3 {
        let [a, b, c] = self.cofactors;
        let along = a * n.x + b * n.y + c * n.z;
        let moved = self.matrix.transform_dir(n);
        let len2 = along.dot(along);
        if len2 <= 0.0 {
            return moved;
        }
        let k = sqrt(moved.dot(moved) / len2);
        along * if self.mirrors { -k } else { k }
    }
}

/// Unit quaternion (x, y, z, w) — the rotation format of baked animation
/// clips (glTF native). Only what rigid-joint animation needs: normalized
/// lerp and conversion to a matrix.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Quat {
    pub const IDENTITY: Quat = Quat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Quat { x, y, z, w }
    }

    pub fn dot(self, o: Quat) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z + self.w * o.w
    }

    pub fn normalized(self) -> Quat {
        let len = sqrt(self.dot(self));
        if len > 1e-12 {
            let inv = 1.0 / len;
            Quat::new(self.x * inv, self.y * inv, self.z * inv, self.w * inv)
        } else {
            Quat::IDENTITY
        }
    }

    /// The inverse of a unit quaternion.
    pub const fn conjugate(self) -> Quat {
        Quat::new(-self.x, -self.y, -self.z, self.w)
    }

    /// Normalized lerp along the shortest arc. For the small per-sample
    /// steps of a baked clip it is indistinguishable from slerp, and needs no
    /// trigonometry (deterministic and cheap on every target).
    pub fn nlerp(self, o: Quat, t: f32) -> Quat {
        let o = if self.dot(o) < 0.0 {
            Quat::new(-o.x, -o.y, -o.z, -o.w)
        } else {
            o
        };
        Quat::new(
            self.x + (o.x - self.x) * t,
            self.y + (o.y - self.y) * t,
            self.z + (o.z - self.z) * t,
            self.w + (o.w - self.w) * t,
        )
        .normalized()
    }
}

/// The Hamilton product `a * b` (apply `b`, then `a`).
impl core::ops::Mul for Quat {
    type Output = Quat;
    fn mul(self, o: Quat) -> Quat {
        Quat::new(
            self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
            self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
        )
    }
}

impl Mat34 {
    /// Matrix from translation, rotation quaternion and scale (applied
    /// scale → rotate → translate, the glTF node convention).
    pub fn from_trs(t: Vec3, q: Quat, s: Vec3) -> Mat34 {
        let Quat { x, y, z, w } = q;
        let (xx, yy, zz) = (x * x, y * y, z * z);
        let (xy, xz, yz) = (x * y, x * z, y * z);
        let (wx, wy, wz) = (w * x, w * y, w * z);
        Mat34 {
            m: [
                [
                    (1.0 - 2.0 * (yy + zz)) * s.x,
                    2.0 * (xy - wz) * s.y,
                    2.0 * (xz + wy) * s.z,
                    t.x,
                ],
                [
                    2.0 * (xy + wz) * s.x,
                    (1.0 - 2.0 * (xx + zz)) * s.y,
                    2.0 * (yz - wx) * s.z,
                    t.y,
                ],
                [
                    2.0 * (xz - wy) * s.x,
                    2.0 * (yz + wx) * s.y,
                    (1.0 - 2.0 * (xx + yy)) * s.z,
                    t.z,
                ],
            ],
        }
    }

    /// Length of each basis column (the per-axis scale).
    pub fn axis_scales(&self) -> Vec3 {
        let col = |c: usize| {
            sqrt(
                self.m[0][c] * self.m[0][c]
                    + self.m[1][c] * self.m[1][c]
                    + self.m[2][c] * self.m[2][c],
            )
        };
        Vec3::new(col(0), col(1), col(2))
    }

    /// Squared length of each basis column (no sqrt).
    pub fn axis_scales_sq(&self) -> Vec3 {
        let col = |c: usize| {
            self.m[0][c] * self.m[0][c] + self.m[1][c] * self.m[1][c] + self.m[2][c] * self.m[2][c]
        };
        Vec3::new(col(0), col(1), col(2))
    }

    /// Largest axis scale — what a bounding sphere radius multiplies by.
    pub fn max_scale(&self) -> f32 {
        let s = self.axis_scales();
        s.x.max(s.y).max(s.z)
    }

    /// Split into (Euler XYZ radians, scale, translation) — the inverse of
    /// [`Mat34::from_rotation_scale_translation`]. Exact for rotation +
    /// per-axis scale; a sheared matrix (non-uniform parent scale with a
    /// rotated child) has no such decomposition and comes back approximated.
    pub fn decompose(&self) -> (Vec3, Vec3, Vec3) {
        let s = self.axis_scales();
        let inv = |v: f32| if v > 1e-12 { 1.0 / v } else { 0.0 };
        let (ix, iy, iz) = (inv(s.x), inv(s.y), inv(s.z));
        let r00 = self.m[0][0] * ix;
        let r10 = self.m[1][0] * ix;
        let r20 = self.m[2][0] * ix;
        let r21 = self.m[2][1] * iy;
        let r22 = self.m[2][2] * iz;
        let rot = Vec3::new(
            atan2(r21, r22),
            atan2(-r20, sqrt(r00 * r00 + r10 * r10)),
            atan2(r10, r00),
        );
        let pos = Vec3::new(self.m[0][3], self.m[1][3], self.m[2][3]);
        (rot, s, pos)
    }
}

// ---------------------------------------------------------------------------
// Vector helpers (issue #183). Written from their definitions; see `scalar`
// for the rules (radians, no libm, the same bits on every target).

impl Vec3 {
    /// `self` with its component along `normal` removed: the vector lying in the
    /// plane through the origin whose normal is `normal` (any length).
    /// `self - normal * (self . normal) / (normal . normal)`; a `normal` shorter
    /// than 1e-6 gives `self` unchanged.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn project_on_plane(self, normal: Vec3) -> Vec3 {
        let nn = normal.dot(normal);
        if nn < 1e-12 {
            return self;
        }
        self - normal * (self.dot(normal) / nn)
    }

    /// The angle from `self` to `to`, in radians, positive when the turn is
    /// counter-clockwise seen from the tip of `axis` in a right-handed
    /// frame (the sign of `axis . (self x to)`, with the sign of 0 being +, as
    /// in [`scalar::sign`](crate::scalar::sign)). The magnitude is
    /// `atan2(|a x b|, a . b)`, in `[0, pi]`, accurate near 0 and near pi.
    /// A zero vector gives 0.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn signed_angle(self, to: Vec3, axis: Vec3) -> f32 {
        let c = self.cross(to);
        let unsigned = crate::trig::atan2(crate::trig::sqrt(c.dot(c)), self.dot(to));
        unsigned * crate::scalar::sign(axis.dot(c))
    }

    /// `self` scaled down to length `max` when it is longer; unchanged
    /// otherwise. A negative `max` is treated as 0.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn clamp_magnitude(self, max: f32) -> Vec3 {
        let max = if max > 0.0 { max } else { 0.0 };
        let sq = self.dot(self);
        if sq > max * max {
            self * (max / crate::trig::sqrt(sq))
        } else {
            self
        }
    }
}

/// The order a set of Euler angles is applied in, as the axes named left to
/// right: [`Zxy`](EulerOrder::Zxy) rotates about Z first, then X, then Y, each
/// about the *fixed* world axes, so the rotation is `Ry * Rx * Rz`. That is
/// Unity's `Quaternion.Euler`. The engine's own matrix path
/// ([`Mat34::from_rotation_scale_translation`]) is [`Xyz`](EulerOrder::Xyz).
/// Angles are always given as a [`Vec3`] of rotations *about* X, Y and Z, in
/// radians, whatever the order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EulerOrder {
    Xyz,
    Xzy,
    Yxz,
    Yzx,
    /// Unity's order.
    Zxy,
    Zyx,
}

impl EulerOrder {
    /// The axes (0 = X, 1 = Y, 2 = Z) in the order they are applied.
    pub const fn axes(self) -> [usize; 3] {
        match self {
            EulerOrder::Xyz => [0, 1, 2],
            EulerOrder::Xzy => [0, 2, 1],
            EulerOrder::Yxz => [1, 0, 2],
            EulerOrder::Yzx => [1, 2, 0],
            EulerOrder::Zxy => [2, 0, 1],
            EulerOrder::Zyx => [2, 1, 0],
        }
    }
}

/// `v` scaled to length 1 with the accurate root (zero below a length of 1e-6,
/// like [`Vec3::normalized`], which keeps the raster's coarser root).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn unit3(v: Vec3) -> Vec3 {
    let len = crate::trig::sqrt(v.dot(v));
    if len < 1e-6 {
        return Vec3::ZERO;
    }
    v * (1.0 / len)
}

/// `q` scaled to length 1 with the accurate root (the identity for a zero one).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn unit4(q: Quat) -> Quat {
    let len = crate::trig::sqrt(q.dot(q));
    if len > 1e-12 {
        let inv = 1.0 / len;
        Quat::new(q.x * inv, q.y * inv, q.z * inv, q.w * inv)
    } else {
        Quat::IDENTITY
    }
}

/// A unit quaternion about one coordinate axis.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn axis_quat(axis: usize, angle: f32) -> Quat {
    let (s, c) = crate::trig::sin_cos(angle * 0.5);
    match axis {
        0 => Quat::new(s, 0.0, 0.0, c),
        1 => Quat::new(0.0, s, 0.0, c),
        _ => Quat::new(0.0, 0.0, s, c),
    }
}

/// The rotation whose columns are the images of X, Y and Z (a rotation matrix
/// given by its basis), by Shepperd's method: branch on the largest of
/// `w, x, y, z` so the divisor is never small.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(crate) fn quat_from_basis(x: Vec3, y: Vec3, z: Vec3) -> Quat {
    let (m00, m01, m02) = (x.x, y.x, z.x);
    let (m10, m11, m12) = (x.y, y.y, z.y);
    let (m20, m21, m22) = (x.z, y.z, z.z);
    let trace = m00 + m11 + m22;
    // The branch with the largest of w, x, y, z: `s` is four times that
    // component, which is `0.25 * s` and sits at `big`; the others are
    // `numerator / s`. One division loop instead of one per branch, with the
    // same arithmetic in each.
    let (s, num, big) = if trace > 0.0 {
        (
            crate::trig::sqrt(trace + 1.0) * 2.0,
            [m21 - m12, m02 - m20, m10 - m01, 0.0],
            3,
        )
    } else if m00 > m11 && m00 > m22 {
        (
            crate::trig::sqrt(1.0 + m00 - m11 - m22) * 2.0,
            [0.0, m01 + m10, m02 + m20, m21 - m12],
            0,
        )
    } else if m11 > m22 {
        (
            crate::trig::sqrt(1.0 + m11 - m00 - m22) * 2.0,
            [m01 + m10, 0.0, m12 + m21, m02 - m20],
            1,
        )
    } else {
        (
            crate::trig::sqrt(1.0 + m22 - m00 - m11) * 2.0,
            [m02 + m20, m12 + m21, 0.0, m10 - m01],
            2,
        )
    };
    let mut c = [0.0f32; 4];
    for (i, out) in c.iter_mut().enumerate() {
        *out = if i == big { 0.25 * s } else { num[i] / s };
    }
    let q = Quat::new(c[0], c[1], c[2], c[3]);
    unit4(q)
}

/// A direction perpendicular to the unit vector `v`, unit length.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn any_perpendicular(v: Vec3) -> Vec3 {
    let pick = if crate::scalar::abs(v.x) < 0.9 {
        Vec3::new(1.0, 0.0, 0.0)
    } else {
        Vec3::new(0.0, 1.0, 0.0)
    };
    unit3(pick.cross(v))
}

/// Rotation operations (issue #183). Angles are radians. A quaternion that is
/// not unit length is normalized by the operations that need it
/// ([`to_euler`](Quat::to_euler), [`slerp`](Quat::slerp)) or divided out
/// ([`inverse`](Quat::inverse), [`angle`](Quat::angle)); [`rotate`](Quat::rotate)
/// takes a unit quaternion.
impl Quat {
    /// The rotation of `angle` radians about `axis` (any length; a zero axis
    /// gives the identity), counter-clockwise looking from the axis tip toward
    /// the origin in a right-handed frame: `angle_axis(FRAC_PI_2, Y)` takes +Z
    /// to +X.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn angle_axis(angle: f32, axis: Vec3) -> Quat {
        let a = unit3(axis);
        if a == Vec3::ZERO {
            return Quat::IDENTITY;
        }
        let (s, c) = crate::trig::sin_cos(angle * 0.5);
        Quat::new(a.x * s, a.y * s, a.z * s, c)
    }

    /// The rotation of Euler angles `rot` (rotations about X, Y and Z) applied
    /// in `order`: `from_euler(EulerOrder::Zxy, e)` is Unity's
    /// `Quaternion.Euler`, in radians.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn from_euler(order: EulerOrder, rot: Vec3) -> Quat {
        let angles = [rot.x, rot.y, rot.z];
        let [i, j, k] = order.axes();
        axis_quat(k, angles[k]) * (axis_quat(j, angles[j]) * axis_quat(i, angles[i]))
    }

    /// The rotation of an authored transform's `rot`, in **degrees**: X, then
    /// Y, then Z ([`EulerOrder::Xyz`]), the rotation
    /// [`Mat34::from_rotation_scale_translation`] approximates. The one place
    /// a scene's angles become a quaternion (the editor, an importer, a
    /// project's own bake), with the same bits on every target.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn from_euler_degrees(rot: [f32; 3]) -> Quat {
        let [x, y, z] = rot.map(f32::to_radians);
        Quat::from_euler(EulerOrder::Xyz, Vec3::new(x, y, z))
    }

    /// The Euler angles (about X, Y, Z, radians) that [`from_euler`](Quat::from_euler)
    /// turns back into this rotation in `order`: the middle angle in
    /// `[-pi/2, pi/2]`, the other two in `[-pi, pi]`. At gimbal lock (the middle
    /// angle within about 3e-4 of +-pi/2, where the first and third axes
    /// coincide) the first angle is 0 and the third takes the whole rotation.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn to_euler(self, order: EulerOrder) -> Vec3 {
        let Quat { x, y, z, w } = unit4(self);
        let (xx, yy, zz) = (x * x, y * y, z * z);
        let m = [
            [
                1.0 - 2.0 * (yy + zz),
                2.0 * (x * y - w * z),
                2.0 * (x * z + w * y),
            ],
            [
                2.0 * (x * y + w * z),
                1.0 - 2.0 * (xx + zz),
                2.0 * (y * z - w * x),
            ],
            [
                2.0 * (x * z - w * y),
                2.0 * (y * z + w * x),
                1.0 - 2.0 * (xx + yy),
            ],
        ];
        let [i, j, k] = order.axes();
        // +1 when (i, j, k) is a cyclic permutation of (X, Y, Z), -1 otherwise.
        let s = if j == (i + 1) % 3 { 1.0 } else { -1.0 };
        let sin_mid = clamp_unit(-s * m[k][i]);
        // cos of the middle angle from the two entries that carry it, not
        // from 1 - sin^2: the difference of two numbers near 1 has no digits left.
        let cos_mid = crate::trig::sqrt(m[k][j] * m[k][j] + m[k][k] * m[k][k]);
        let mut a = [0.0f32; 3];
        a[j] = crate::trig::atan2(sin_mid, cos_mid);
        if cos_mid > 3e-4 {
            a[i] = crate::trig::atan2(s * m[k][j], m[k][k]);
            a[k] = crate::trig::atan2(s * m[j][i], m[i][i]);
        } else {
            a[i] = 0.0;
            a[k] = crate::trig::atan2(-s * m[i][j], m[j][j]);
        }
        Vec3::new(a[0], a[1], a[2])
    }

    /// The rotation whose forward (+Z) is `forward` and whose up (+Y) is as
    /// close to `up` as the two allow, in the engine's left-handed view
    /// convention (`Mat34::look_at`): right is `up x forward`. A zero `forward`
    /// gives the identity; an `up` along `forward` picks any perpendicular one.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn look_rotation(forward: Vec3, up: Vec3) -> Quat {
        let z = unit3(forward);
        if z == Vec3::ZERO {
            return Quat::IDENTITY;
        }
        let mut x = up.cross(z);
        if x.dot(x) < 1e-12 {
            x = any_perpendicular(z);
        }
        let x = unit3(x);
        let y = z.cross(x);
        quat_from_basis(x, y, z)
    }

    /// The shortest rotation that takes the direction `from` to the direction
    /// `to` (any lengths; a zero vector gives the identity). Opposite
    /// directions turn half a turn about some perpendicular axis.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn from_to(from: Vec3, to: Vec3) -> Quat {
        let f = unit3(from);
        let t = unit3(to);
        if f == Vec3::ZERO || t == Vec3::ZERO {
            return Quat::IDENTITY;
        }
        let d = f.dot(t);
        if d < -0.999_999 {
            let a = any_perpendicular(f);
            return Quat::new(a.x, a.y, a.z, 0.0);
        }
        // (f x t, 1 + f . t) has half the angle: |q| = 2 cos(theta / 2).
        let c = f.cross(t);
        unit4(Quat::new(c.x, c.y, c.z, 1.0 + d))
    }

    /// `v` rotated by this unit quaternion: `v + 2 u x (u x v + w v)`, with `u` the
    /// vector part.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn rotate(self, v: Vec3) -> Vec3 {
        let u = Vec3::new(self.x, self.y, self.z);
        v + u.cross(u.cross(v) + v * self.w) * 2.0
    }

    /// The rotation that undoes this one: the conjugate over the squared
    /// length, so it is right for a non-unit quaternion too. A zero
    /// quaternion gives the identity.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn inverse(self) -> Quat {
        let n = self.dot(self);
        if n < 1e-24 {
            return Quat::IDENTITY;
        }
        let inv = 1.0 / n;
        Quat::new(-self.x * inv, -self.y * inv, -self.z * inv, self.w * inv)
    }

    /// The angle, in radians in `[0, pi]`, of the rotation that takes `self`
    /// to `o`: `2 atan2(|v|, |w|)` of `self^-1 * o`, which is exact near 0 and
    /// does not need unit inputs (the rotations `q` and `-q` are 0 apart).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn angle(self, o: Quat) -> f32 {
        let d = self.conjugate() * o;
        let v = crate::trig::sqrt(d.x * d.x + d.y * d.y + d.z * d.z);
        2.0 * crate::trig::atan2(v, crate::scalar::abs(d.w))
    }

    /// Spherical interpolation from `self` to `o` along the shortest arc, with
    /// `t` limited to `[0, 1]`: constant angular speed, unlike
    /// [`nlerp`](Quat::nlerp). Inputs are normalized first.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn slerp(self, o: Quat, t: f32) -> Quat {
        self.slerp_unclamped(o, crate::scalar::clamp01(t))
    }

    /// [`slerp`](Quat::slerp) for any `t`: it keeps turning past `o` or before `self`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn slerp_unclamped(self, o: Quat, t: f32) -> Quat {
        let a = unit4(self);
        let mut b = unit4(o);
        if a.dot(b) < 0.0 {
            b = Quat::new(-b.x, -b.y, -b.z, -b.w);
        }
        // theta = angle between them = 2 atan(|b - a| / |b + a|), stable at 0.
        let (dx, dy, dz, dw) = (b.x - a.x, b.y - a.y, b.z - a.z, b.w - a.w);
        let (sx, sy, sz, sw) = (b.x + a.x, b.y + a.y, b.z + a.z, b.w + a.w);
        let diff = crate::trig::sqrt(dx * dx + dy * dy + dz * dz + dw * dw);
        let sum = crate::trig::sqrt(sx * sx + sy * sy + sz * sz + sw * sw);
        let theta = 2.0 * crate::trig::atan2(diff, sum);
        let (s_theta, _) = crate::trig::sin_cos(theta);
        if s_theta < 1e-4 {
            // Nearly the same rotation: the arc is shorter than the sine's
            // precision, and a straight line is the arc.
            return unit4(Quat::new(
                a.x + (b.x - a.x) * t,
                a.y + (b.y - a.y) * t,
                a.z + (b.z - a.z) * t,
                a.w + (b.w - a.w) * t,
            ));
        }
        let (s0, _) = crate::trig::sin_cos((1.0 - t) * theta);
        let (s1, _) = crate::trig::sin_cos(t * theta);
        let (k0, k1) = (s0 / s_theta, s1 / s_theta);
        Quat::new(
            a.x * k0 + b.x * k1,
            a.y * k0 + b.y * k1,
            a.z * k0 + b.z * k1,
            a.w * k0 + b.w * k1,
        )
    }
}

/// `v` limited to `[-1, 1]` (a NaN gives 0) for the arcsine in
/// [`Quat::to_euler`].
fn clamp_unit(v: f32) -> f32 {
    if v > 1.0 {
        1.0
    } else if v < -1.0 {
        -1.0
    } else if !v.is_nan() {
        v
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_angle_fast_path_matches_sin_cos() {
        // from_rotation_scale_translation skips sin/cos for +0.0 angles;
        // that is only output-identical while these hold bit for bit.
        assert_eq!(sin(0.0).to_bits(), 0.0f32.to_bits());
        assert_eq!(cos(0.0).to_bits(), 1.0f32.to_bits());
        let full = |r: Vec3, s: Vec3, p: Vec3| {
            let (sx, cx) = (sin(r.x), cos(r.x));
            let (sy, cy) = (sin(r.y), cos(r.y));
            let (sz, cz) = (sin(r.z), cos(r.z));
            [
                cz * cy * s.x,
                (cz * sy * sx - sz * cx) * s.y,
                cy * cx * s.z,
                p.x,
            ]
        };
        let (r, sc, p) = (
            Vec3::new(0.0, 0.7, 0.0),
            Vec3::new(2.0, 1.0, 3.0),
            Vec3::ONE,
        );
        let m = Mat34::from_rotation_scale_translation(r, sc, p);
        let want = full(r, sc, p);
        let got = [m.m[0][0], m.m[0][1], m.m[2][2], m.m[0][3]];
        assert_eq!(got.map(f32::to_bits), want.map(f32::to_bits));
    }

    #[test]
    fn sin_cos_are_close_to_std() {
        for i in -100..=100 {
            let x = i as f32 * 0.1;
            assert!((sin(x) - x.sin()).abs() < 2e-3, "sin({x})");
            assert!((cos(x) - x.cos()).abs() < 2e-3, "cos({x})");
        }
    }

    #[test]
    fn atan2_is_close_to_std() {
        for i in 0..256 {
            let a = i as f32 / 256.0 * core::f32::consts::TAU - core::f32::consts::PI;
            for r in [0.001f32, 1.0, 300.0] {
                let (y, x) = (a.sin() * r, a.cos() * r);
                let d = (atan2(y, x) - y.atan2(x)).abs();
                assert!(d < 6e-3, "atan2({y}, {x}): diff {d}");
            }
        }
        assert_eq!(atan2(0.0, 0.0), 0.0);
        // Axes hit the exact quadrant boundaries.
        assert!((atan2(1.0, 0.0) - core::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!((atan2(-1.0, 0.0) + core::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!((atan2(0.0, -1.0) - core::f32::consts::PI).abs() < 1e-6);
    }

    #[test]
    fn sqrt_is_close_to_std() {
        for i in 0..1000 {
            let x = i as f32 * 0.37;
            assert!((sqrt(x) - x.sqrt()).abs() < 1e-3 * (x + 1.0), "sqrt({x})");
        }
        assert_eq!(sqrt(0.0), 0.0);
        assert_eq!(sqrt(-4.0), 0.0);
    }

    #[test]
    fn vec3_cross_and_normalize() {
        let x = Vec3::new(1.0, 0.0, 0.0);
        let y = Vec3::new(0.0, 1.0, 0.0);
        let z = x.cross(y);
        assert!((z.z - 1.0).abs() < 1e-6);
        let n = Vec3::new(3.0, 0.0, 4.0).normalized();
        assert!((n.dot(n) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn identity_transforms_nothing() {
        let p = Vec3::new(1.0, 2.0, 3.0);
        let q = Mat34::IDENTITY.transform_point(p);
        assert_eq!(p, q);
    }

    #[test]
    fn look_at_centers_the_target() {
        let view = Mat34::look_at(
            Vec3::new(0.0, 0.0, -5.0),
            Vec3::ZERO,
            Vec3::new(0.0, 1.0, 0.0),
        );
        let t = view.transform_point(Vec3::ZERO);
        // Target lands on the view axis, 5 units in front.
        assert!(t.x.abs() < 1e-4 && t.y.abs() < 1e-4);
        assert!((t.z - 5.0).abs() < 1e-3);
    }

    #[test]
    fn look_at_does_not_mirror() {
        // Camera at -Z looking at the origin: world +X must stay +X in view
        // space (and +Y up stays +Y).
        let view = Mat34::look_at(
            Vec3::new(0.0, 0.0, -5.0),
            Vec3::ZERO,
            Vec3::new(0.0, 1.0, 0.0),
        );
        let px = view.transform_point(Vec3::new(1.0, 0.0, 0.0));
        assert!(px.x > 0.9, "+X world mirrored to {}", px.x);
        let py = view.transform_point(Vec3::new(0.0, 1.0, 0.0));
        assert!(py.y > 0.9, "+Y world flipped to {}", py.y);
    }

    #[test]
    fn model_matrix_scales_and_translates() {
        let m = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(2.0, 2.0, 2.0),
            Vec3::new(10.0, 0.0, 0.0),
        );
        let p = m.transform_point(Vec3::new(1.0, 1.0, 1.0));
        assert_eq!(p, Vec3::new(12.0, 2.0, 2.0));
    }

    #[test]
    fn quat_identity_matrix_is_identity() {
        let m = Mat34::from_trs(Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
        assert_eq!(m, Mat34::IDENTITY);
    }

    #[test]
    fn quat_matches_euler_for_a_single_axis() {
        // 90 degrees around Y.
        let h = core::f32::consts::FRAC_PI_4;
        let q = Quat::new(0.0, h.sin(), 0.0, h.cos());
        let a = Mat34::from_trs(Vec3::ZERO, q, Vec3::ONE);
        let b = Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, core::f32::consts::FRAC_PI_2, 0.0),
            Vec3::ONE,
            Vec3::ZERO,
        );
        for r in 0..3 {
            for c in 0..4 {
                assert!((a.m[r][c] - b.m[r][c]).abs() < 3e-3, "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn nlerp_takes_the_short_way_and_stays_unit() {
        let a = Quat::IDENTITY;
        let b = Quat::new(0.0, 0.0, 0.0, -1.0); // same rotation, other sign
        let m = a.nlerp(b, 0.5);
        assert!((m.dot(m) - 1.0).abs() < 1e-3);
        assert!(m.w.abs() > 0.99);
    }

    #[test]
    fn decompose_round_trips_euler_scale_translation() {
        let rot = Vec3::new(0.3, -0.7, 1.2);
        let scale = Vec3::new(2.0, 0.5, 1.5);
        let pos = Vec3::new(1.0, -2.0, 3.0);
        let m = Mat34::from_rotation_scale_translation(rot, scale, pos);
        let (r, s, p) = m.decompose();
        let back = Mat34::from_rotation_scale_translation(r, s, p);
        for i in 0..3 {
            for j in 0..4 {
                assert!((m.m[i][j] - back.m[i][j]).abs() < 1e-2, "{m:?} vs {back:?}");
            }
        }
        assert!((s.x - 2.0).abs() < 1e-2 && (s.y - 0.5).abs() < 1e-2);
        assert_eq!(p, pos);
    }
}
