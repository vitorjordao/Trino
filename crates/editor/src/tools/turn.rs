//! Rotations as people wrote them, in 64 bits.
//!
//! The engine core uses fast approximate trigonometry (the same on every
//! console); the editor must not round-trip authored angles through it, or a
//! pure Y spin would leak ~0.2° into X and Z. The tools turn things here, stay
//! on the Euler angles nearest the ones an entity had, and round to 0.001°.
//! What they write goes through [`Transform::set_rot`], so an entity with an
//! exact rotation (ADR 0096) has both forms agree.

use trino_core::{Mat34, Quat, Vec3};
use trino_scene::Transform;

pub type V3 = [f64; 3];
/// Rows of a 3×3 matrix.
pub type M3 = [[f64; 3]; 3];

pub const IDENTITY: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

pub fn v3(v: Vec3) -> V3 {
    [f64::from(v.x), f64::from(v.y), f64::from(v.z)]
}

pub fn vec3(v: V3) -> Vec3 {
    Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32)
}

/// From `a` to `b`.
pub fn between(a: Vec3, b: Vec3) -> V3 {
    let (a, b) = (v3(a), v3(b));
    std::array::from_fn(|i| b[i] - a[i])
}

pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// `v` one metre long, to the last digit (the core's square root is the
/// consoles' fast one); zero as it is.
pub fn unit(v: Vec3) -> Vec3 {
    let v = v3(v);
    let n = len(v);
    vec3(if n > 0.0 { v.map(|c| c / n) } else { v })
}

pub fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

pub fn apply(m: &M3, v: V3) -> V3 {
    m.map(|row| dot(row, v))
}

pub fn transposed(a: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| a[j][i]))
}

pub fn column(m: &M3, k: usize) -> V3 {
    m.map(|row| row[k])
}

/// `m` with column `k` times `by[k]`: `m` after a scale.
pub fn scaled(m: &M3, by: V3) -> M3 {
    m.map(|row| std::array::from_fn(|k| row[k] * by[k]))
}

/// `None` for one that flattens space (a scale of zero).
pub fn inverse(m: &M3) -> Option<M3> {
    let c = |i: usize, j: usize| {
        let (a, b) = ((i + 1) % 3, (i + 2) % 3);
        let (p, q) = ((j + 1) % 3, (j + 2) % 3);
        m[a][p] * m[b][q] - m[a][q] * m[b][p]
    };
    let det = m[0][0] * c(0, 0) + m[0][1] * c(0, 1) + m[0][2] * c(0, 2);
    // (Against its own size: a scene of millimetres is not flat.)
    let size: f64 = (0..3).map(|k| len(column(m, k))).product();
    (det.is_finite() && det.abs() > 1e-9 * size && size > 0.0)
        .then(|| std::array::from_fn(|i| std::array::from_fn(|j| c(j, i) / det)))
}

pub fn linear(m: &Mat34) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| f64::from(m.m[i][j])))
}

/// Sine and cosine of an angle in degrees, exact at the quarter turns.
fn sin_cos(deg: f64) -> (f64, f64) {
    let quarter = (deg / 90.0).round();
    let (s, c) = (deg - quarter * 90.0).to_radians().sin_cos();
    match quarter.rem_euclid(4.0) as u8 {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

/// R = Rz · Ry · Rx (the engine's Euler XYZ convention), degrees.
pub fn euler(deg: [f32; 3]) -> M3 {
    let [(sx, cx), (sy, cy), (sz, cz)] = deg.map(|d| sin_cos(f64::from(d)));
    [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ]
}

/// The rotation of a unit quaternion.
pub fn of_quat(q: Quat) -> M3 {
    let [x, y, z, w] = [q.x, q.y, q.z, q.w].map(f64::from);
    let n = 2.0 / (x * x + y * y + z * z + w * w);
    [
        [
            1.0 - n * (y * y + z * z),
            n * (x * y - w * z),
            n * (x * z + w * y),
        ],
        [
            n * (x * y + w * z),
            1.0 - n * (x * x + z * z),
            n * (y * z - w * x),
        ],
        [
            n * (x * z - w * y),
            n * (y * z + w * x),
            1.0 - n * (x * x + y * y),
        ],
    ]
}

/// What `t` turns by: its exact rotation, else its angles.
pub fn of(t: &Transform) -> M3 {
    match t.exact_rotation() {
        Some(q) => of_quat(q),
        None => euler(t.rot),
    }
}

/// `deg` about the unit vector along `axis` (Rodrigues).
pub fn about(axis: Vec3, deg: f32) -> M3 {
    let k = v3(axis);
    let n = len(k);
    if n < 1e-12 {
        return IDENTITY;
    }
    let [x, y, z] = k.map(|v| v / n);
    let (s, c) = sin_cos(f64::from(deg));
    let t = 1.0 - c;
    [
        [c + x * x * t, x * y * t - z * s, x * z * t + y * s],
        [y * x * t + z * s, c + y * y * t, y * z * t - x * s],
        [z * x * t - y * s, z * y * t + x * s, c + z * z * t],
    ]
}

/// The shortest turn that takes the direction `from` to `to`.
pub fn from_to(from: Vec3, to: Vec3) -> M3 {
    let unit = |v: Vec3| {
        let v = v3(v);
        let n = len(v);
        (n > 1e-12).then(|| v.map(|c| c / n))
    };
    let (Some(f), Some(t)) = (unit(from), unit(to)) else {
        return IDENTITY;
    };
    let cross = [
        f[1] * t[2] - f[2] * t[1],
        f[2] * t[0] - f[0] * t[2],
        f[0] * t[1] - f[1] * t[0],
    ];
    let (s, c) = (len(cross), dot(f, t));
    if s < 1e-9 {
        if c > 0.0 {
            return IDENTITY;
        }
        // Half a turn about any axis square to it.
        let least = (0..3).min_by(|&a, &b| f[a].abs().total_cmp(&f[b].abs()));
        let mut e = [0.0; 3];
        e[least.unwrap_or(0)] = 1.0;
        let along = dot(e, f);
        let axis: V3 = std::array::from_fn(|i| e[i] - f[i] * along);
        return about(vec3(axis), 180.0);
    }
    let [x, y, z] = cross.map(|v| v / s);
    let t = 1.0 - c;
    [
        [c + x * x * t, x * y * t - z * s, x * z * t + y * s],
        [y * x * t + z * s, c + y * y * t, y * z * t - x * s],
        [z * x * t - y * s, z * y * t + x * s, c + z * z * t],
    ]
}

/// `angle` shifted by multiples of 360° to land nearest `reference`.
fn near(angle: f64, reference: f64) -> f64 {
    angle + ((reference - angle) / 360.0).round() * 360.0
}

/// Euler XYZ (degrees) of a rotation, choosing between the two equivalent
/// solutions the one closest to `reference` (continuity: a Y spin past 90°
/// stays a Y spin instead of flipping X and Z by 180°).
pub fn to_euler(r: &M3, reference: [f32; 3]) -> [f32; 3] {
    let reference = reference.map(f64::from);
    let sy = (-r[2][0]).clamp(-1.0, 1.0);
    let y = sy.asin();
    let (x, z) = if sy.abs() < 0.999_999_9 {
        (r[2][1].atan2(r[2][2]), r[1][0].atan2(r[0][0]))
    } else {
        // Gimbal lock (y = ±90°): only x ∓ z is defined. Keep the reference
        // X and solve Z. With R = Rz·Ry·Rx and sy = 1: r01 = sin(x−z),
        // r11 = cos(x−z); with sy = −1: r01 = −sin(x+z), r11 = cos(x+z).
        let x = reference[0].to_radians();
        let z = if sy > 0.0 {
            x - r[0][1].atan2(r[1][1])
        } else {
            (-r[0][1]).atan2(r[1][1]) - x
        };
        (x, z)
    };
    let a = [x.to_degrees(), y.to_degrees(), z.to_degrees()];
    let b = [a[0] + 180.0, 180.0 - a[1], a[2] + 180.0];
    let fit = |s: V3| -> (V3, f64) {
        let v: V3 = std::array::from_fn(|i| near(s[i], reference[i]));
        let d = (0..3).map(|i| (v[i] - reference[i]).abs()).sum();
        (v, d)
    };
    let (va, da) = fit(a);
    let (vb, db) = fit(b);
    let v = if db < da { vb } else { va };
    // (Never -0.0, which a file would show.)
    v.map(|d| ((d * 1000.0).round() / 1000.0 + 0.0) as f32)
}

/// The local Euler rotation (degrees) that gives an entity under `parent`
/// (its parent's world matrix) the world rotation `world_deg`, choosing the
/// angles nearest `reference` (its current ones). The parent's scale is
/// left out: only its rotation counts.
pub fn local_rotation(parent: &Mat34, world_deg: [f32; 3], reference: [f32; 3]) -> [f32; 3] {
    let p = linear(parent);
    let by = std::array::from_fn(|k| match len(column(&p, k)) {
        l if l > 1e-9 => 1.0 / l,
        _ => 1.0,
    });
    let p = scaled(&p, by);
    to_euler(&mul(&transposed(&p), &euler(world_deg)), reference)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &M3, b: &M3, eps: f64) -> bool {
        (0..9).all(|i| (a[i / 3][i % 3] - b[i / 3][i % 3]).abs() < eps)
    }

    #[test]
    fn a_quarter_turn_is_exact() {
        let y = about(Vec3::new(0.0, 1.0, 0.0), 90.0);
        assert_eq!(apply(&y, [1.0, 2.0, 0.0]), [0.0, 2.0, -1.0]);
        for (deg, want) in [
            (0.0, (0.0, 1.0)),
            (-90.0, (-1.0, 0.0)),
            (180.0, (0.0, -1.0)),
            (270.0, (-1.0, 0.0)),
            (450.0, (1.0, 0.0)),
        ] {
            let (s, c) = sin_cos(deg);
            assert_eq!((s + 0.0, c + 0.0), want, "{deg}");
        }
        let (s, c) = sin_cos(33.0);
        assert!((s - 33f64.to_radians().sin()).abs() < 1e-15);
        assert!((c - 33f64.to_radians().cos()).abs() < 1e-15);
    }

    /// The matrix, the quaternion and the angles are one rotation.
    #[test]
    fn the_three_forms_agree() {
        for deg in [[0.0; 3], [10.0, -75.0, 200.0], [-30.0, 90.0, 45.0]] {
            let m = euler(deg);
            let q = of_quat(Quat::from_euler_degrees(deg));
            assert!(close(&m, &q, 1e-6), "{deg:?}");
            let back = euler(to_euler(&m, deg));
            assert!(close(&m, &back, 1e-4), "{deg:?}");
        }
        let t = Transform {
            rot: [0.0, 30.0, 0.0],
            quat: Some([0.0, 0.0, 0.0, 1.0]),
            ..Transform::default()
        };
        assert!(close(&of(&t), &IDENTITY, 1e-12), "the quaternion is it");
    }

    #[test]
    fn angles_stay_near_the_ones_there_were() {
        // A Y spin past 90 degrees stays a Y spin.
        let m = euler([0.0, 170.0, 0.0]);
        assert_eq!(to_euler(&m, [0.0, 165.0, 0.0]), [0.0, 170.0, 0.0]);
        assert_eq!(to_euler(&m, [0.0, 530.0, 0.0]), [0.0, 530.0, 0.0]);
        // 200° + 15° about Y reads back as (0, 215, 0), not as the equal
        // (180, -35, 180), and with no noise on X and Z.
        let y = Vec3::new(0.0, 1.0, 0.0);
        for (start, by, want) in [(200.0, 15.0, 215.0), (80.0, 30.0, 110.0)] {
            let start = [0.0, start, 0.0];
            let r = to_euler(&mul(&about(y, by), &euler(start)), start);
            assert_eq!(r, [0.0, want, 0.0]);
        }
        // At gimbal lock X stays and the matrix comes back.
        for deg in [[25.0, 90.0, 40.0], [-20.0, -90.0, 45.0]] {
            let e = to_euler(&euler(deg), deg);
            assert_eq!(e[0], deg[0]);
            assert!(close(&euler(e), &euler(deg), 1e-4), "{e:?}");
        }
    }

    #[test]
    fn the_shortest_turn_between_two_directions() {
        let up = Vec3::new(0.0, 1.0, 0.0);
        for to in [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.3, -0.8, 0.5),
            Vec3::new(0.0, -2.0, 0.0),
            up,
        ] {
            let m = from_to(up, to);
            let got = apply(&m, [0.0, 1.0, 0.0]);
            let want = v3(unit(to));
            assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1e-6), "{to:?}");
            assert!(close(&mul(&m, &transposed(&m)), &IDENTITY, 1e-9));
        }
        assert_eq!(from_to(up, up * 3.0), IDENTITY);
        assert_eq!(from_to(Vec3::ZERO, up), IDENTITY);
    }

    #[test]
    fn inverses_undo_and_flat_ones_have_none() {
        let m = scaled(&euler([10.0, 50.0, -20.0]), [0.0001, -0.0002, 0.0004]);
        let id = mul(&inverse(&m).unwrap(), &m);
        assert!(
            close(&id, &IDENTITY, 1e-9),
            "a tenth of a millimetre is not flat"
        );
        assert!(inverse(&scaled(&IDENTITY, [1.0, 0.0, 1.0])).is_none());
    }
}
