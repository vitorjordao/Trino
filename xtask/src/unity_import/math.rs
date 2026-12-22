//! The importer's math, in `f64`: Unity's quaternion to the scene's Euler
//! degrees, 3x4 affine matrices, and the facts about a box's turn the
//! collider mapping needs.
//!
//! The engine composes a rotation as `R = Rz · Ry · Rx` from Euler angles
//! (`Mat34::from_rotation_scale_translation`), the columns then scaled; the
//! frame is left-handed with +Y up, as Unity's. So nothing is mirrored: the
//! quaternion's matrix is converted to the three angles, and that is all.

/// A 3x4 affine matrix, row-major: the same layout as the export's `mat34`
/// and the engine's `Mat34`.
pub type Mat = [[f64; 4]; 3];

pub const IDENTITY: Mat = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

/// `a · b` (apply `b` first).
pub fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut m = [[0.0; 4]; 3];
    for (r, row) in m.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            *cell =
                (0..3).map(|k| a[r][k] * b[k][c]).sum::<f64>() + if c == 3 { a[r][3] } else { 0.0 };
        }
    }
    m
}

/// The inverse of the affine matrix, `None` when its 3x3 is singular.
pub fn inverse(m: &Mat) -> Option<Mat> {
    let a = |r: usize, c: usize| m[r][c];
    let det = a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1))
        - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0));
    if det.abs() < 1e-18 || !det.is_finite() {
        return None;
    }
    let i = 1.0 / det;
    let r = [
        [
            (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1)) * i,
            (a(0, 2) * a(2, 1) - a(0, 1) * a(2, 2)) * i,
            (a(0, 1) * a(1, 2) - a(0, 2) * a(1, 1)) * i,
        ],
        [
            (a(1, 2) * a(2, 0) - a(1, 0) * a(2, 2)) * i,
            (a(0, 0) * a(2, 2) - a(0, 2) * a(2, 0)) * i,
            (a(0, 2) * a(1, 0) - a(0, 0) * a(1, 2)) * i,
        ],
        [
            (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0)) * i,
            (a(0, 1) * a(2, 0) - a(0, 0) * a(2, 1)) * i,
            (a(0, 0) * a(1, 1) - a(0, 1) * a(1, 0)) * i,
        ],
    ];
    let mut out = [[0.0; 4]; 3];
    for row in 0..3 {
        for col in 0..3 {
            out[row][col] = r[row][col];
        }
        out[row][3] = -(0..3).map(|k| r[row][k] * m[k][3]).sum::<f64>();
    }
    Some(out)
}

/// The point `p` transformed by `m`.
pub fn point(m: &Mat, p: [f64; 3]) -> [f64; 3] {
    let mut o = [0.0; 3];
    for (r, v) in o.iter_mut().enumerate() {
        *v = m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3];
    }
    o
}

/// A matrix from `[f32; 12]`-like numbers (the export's `mat34`).
pub fn from_flat(v: &[f64]) -> Option<Mat> {
    if v.len() != 12 {
        return None;
    }
    let mut m = IDENTITY;
    for r in 0..3 {
        for c in 0..4 {
            m[r][c] = v[r * 4 + c];
        }
    }
    Some(m)
}

/// The rotation matrix of a unit quaternion `(x, y, z, w)`, as Unity's
/// `Matrix4x4.Rotate` (column vectors).
pub fn quat_matrix(q: [f64; 4]) -> [[f64; 3]; 3] {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let [x, y, z, w] = if n > 0.0 {
        [q[0] / n, q[1] / n, q[2] / n, q[3] / n]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// Euler degrees `[x, y, z]` with `R = Rz · Ry · Rx`, and whether the
/// rotation sat at the gimbal case (Y near ±90°), where X and Z are one
/// angle: Z is then 0 and X carries the whole turn.
pub fn euler_degrees(r: &[[f64; 3]; 3]) -> ([f64; 3], bool) {
    // R[2][0] = -sin(y).
    let sy = (-r[2][0]).clamp(-1.0, 1.0);
    let y = sy.asin();
    let cy = (r[0][0] * r[0][0] + r[1][0] * r[1][0]).sqrt();
    let (x, z, gimbal) = if cy > 1e-6 {
        (r[2][1].atan2(r[2][2]), r[1][0].atan2(r[0][0]), false)
    } else {
        ((-r[1][2]).atan2(r[1][1]), 0.0, true)
    };
    ([x.to_degrees(), y.to_degrees(), z.to_degrees()], gimbal)
}

/// The matrix the engine builds from these Euler degrees (the exact
/// formula; the engine's own `sin` and `cos` are a polynomial, which is why
/// the audit looks at the engine's matrix and not at this one).
#[cfg(test)]
pub fn from_euler(deg: [f64; 3]) -> [[f64; 3]; 3] {
    let (sx, cx) = deg[0].to_radians().sin_cos();
    let (sy, cy) = deg[1].to_radians().sin_cos();
    let (sz, cz) = deg[2].to_radians().sin_cos();
    [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ]
}

/// The length of column `c` of the 3x3.
pub fn column_len(m: &Mat, c: usize) -> f64 {
    (m[0][c] * m[0][c] + m[1][c] * m[1][c] + m[2][c] * m[2][c]).sqrt()
}

/// How a box (an object's world matrix) is turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    /// A multiple of a quarter turn about Y (or none): an axis-aligned box.
    Aligned,
    /// About Y only, by any angle: the engine's `Yaw` box.
    Yawed,
    /// Pitch or roll, or a shear: the engine keeps the bounding box.
    Tilted,
}

/// What the engine's `box_turn` would make of this world matrix (ADR 0035
/// §17): the Y column vertical, the X and Z columns horizontal and
/// perpendicular, each within 1e-4 of its length.
pub fn box_turn(world: &Mat) -> Turn {
    let len = |c| column_len(world, c).max(1e-12);
    let col = |c: usize| [world[0][c], world[1][c], world[2][c]];
    let (x, y, z) = (col(0), col(1), col(2));
    let tol = 1e-4;
    let vertical = x[1].abs() <= tol * len(0)
        && z[1].abs() <= tol * len(2)
        && y[0].abs() <= tol * len(1)
        && y[2].abs() <= tol * len(1);
    let dot = x[0] * z[0] + x[2] * z[2];
    let perpendicular = dot.abs() <= tol * len(0) * len(2);
    if !(vertical && perpendicular) {
        return Turn::Tilted;
    }
    // Fold to the angle in (-45, 45]: aligned when it is a quarter turn.
    let (ax, az) = (x[0] / len(0), x[2] / len(0));
    if az.abs() <= tol || ax.abs() <= tol {
        Turn::Aligned
    } else {
        Turn::Yawed
    }
}

/// Euclidean distance.
pub fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q_about(axis: [f64; 3], deg: f64) -> [f64; 4] {
        let h = deg.to_radians() / 2.0;
        let s = h.sin();
        [axis[0] * s, axis[1] * s, axis[2] * s, h.cos()]
    }

    fn close(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) {
        for r in 0..3 {
            for c in 0..3 {
                assert!((a[r][c] - b[r][c]).abs() < 1e-6, "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn euler_round_trips_every_octant_of_angles() {
        for x in [-170.0, -90.0, -33.0, 0.0, 17.0, 90.0, 140.0] {
            for y in [-80.0, -45.0, 0.0, 30.0, 85.0] {
                for z in [-160.0, -1.0, 0.0, 45.0, 120.0] {
                    let r = from_euler([x, y, z]);
                    let (e, gimbal) = euler_degrees(&r);
                    assert!(!gimbal);
                    close(&from_euler(e), &r);
                }
            }
        }
    }

    #[test]
    fn the_quaternions_matrix_goes_through_the_euler_angles() {
        // A turn about three axes, composed from quaternions.
        let r = quat_matrix(q_about([0.0, 0.0, 1.0], 20.0));
        let (e, _) = euler_degrees(&r);
        assert!((e[2] - 20.0).abs() < 1e-9 && e[0].abs() < 1e-9 && e[1].abs() < 1e-9);
        let r = quat_matrix(q_about([1.0, 0.0, 0.0], -35.0));
        let (e, _) = euler_degrees(&r);
        assert!((e[0] + 35.0).abs() < 1e-9);
        close(&from_euler(e), &r);
    }

    #[test]
    fn the_gimbal_case_keeps_the_rotation() {
        for y in [90.0, -90.0] {
            // Unity's (30, 90, 0) and a turn of exactly 90 about Y.
            for q in [
                q_about([0.0, 1.0, 0.0], y),
                quat_matrix_compose(30.0, y, 10.0),
            ] {
                let r = quat_matrix(q);
                let (e, gimbal) = euler_degrees(&r);
                assert!(gimbal, "{e:?}");
                assert_eq!(e[2], 0.0);
                close(&from_euler(e), &r);
            }
        }
    }

    /// A quaternion for the engine's order from three angles, by matrices.
    fn quat_matrix_compose(x: f64, y: f64, z: f64) -> [f64; 4] {
        let r = from_euler([x, y, z]);
        // Matrix to quaternion (the trace branch is enough for this test).
        let t = r[0][0] + r[1][1] + r[2][2];
        if t > 0.0 {
            let s = (t + 1.0).sqrt() * 2.0;
            [
                (r[2][1] - r[1][2]) / s,
                (r[0][2] - r[2][0]) / s,
                (r[1][0] - r[0][1]) / s,
                0.25 * s,
            ]
        } else if r[1][1] > r[0][0] && r[1][1] >= r[2][2] {
            let s = (1.0 + r[1][1] - r[0][0] - r[2][2]).sqrt() * 2.0;
            [
                (r[0][1] + r[1][0]) / s,
                0.25 * s,
                (r[1][2] + r[2][1]) / s,
                (r[0][2] - r[2][0]) / s,
            ]
        } else if r[0][0] > r[2][2] {
            let s = (1.0 + r[0][0] - r[1][1] - r[2][2]).sqrt() * 2.0;
            [
                0.25 * s,
                (r[0][1] + r[1][0]) / s,
                (r[0][2] + r[2][0]) / s,
                (r[2][1] - r[1][2]) / s,
            ]
        } else {
            let s = (1.0 + r[2][2] - r[0][0] - r[1][1]).sqrt() * 2.0;
            [
                (r[0][2] + r[2][0]) / s,
                (r[1][2] + r[2][1]) / s,
                0.25 * s,
                (r[1][0] - r[0][1]) / s,
            ]
        }
    }

    #[test]
    fn inverse_undoes_the_matrix() {
        let m = [
            [0.8, -0.3, 0.1, 4.0],
            [0.2, 1.1, 0.0, -2.0],
            [0.0, 0.4, 2.0, 9.0],
        ];
        let i = inverse(&m).unwrap();
        let id = mul(&m, &i);
        for (r, row) in id.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                let want = if r == c { 1.0 } else { 0.0 };
                assert!((v - want).abs() < 1e-12);
            }
        }
        assert!(inverse(&[[0.0; 4]; 3]).is_none());
    }

    #[test]
    fn a_boxs_turn_is_told_from_its_matrix() {
        let rot = |x, y, z| {
            let r = from_euler([x, y, z]);
            [
                [r[0][0], r[0][1], r[0][2], 1.0],
                [r[1][0], r[1][1], r[1][2], 2.0],
                [r[2][0], r[2][1], r[2][2], 3.0],
            ]
        };
        assert_eq!(box_turn(&rot(0.0, 0.0, 0.0)), Turn::Aligned);
        assert_eq!(box_turn(&rot(0.0, 90.0, 0.0)), Turn::Aligned);
        assert_eq!(box_turn(&rot(0.0, 30.0, 0.0)), Turn::Yawed);
        assert_eq!(box_turn(&rot(16.5, 0.0, 0.0)), Turn::Tilted);
        assert_eq!(box_turn(&rot(0.0, 30.0, 10.0)), Turn::Tilted);
    }
}
