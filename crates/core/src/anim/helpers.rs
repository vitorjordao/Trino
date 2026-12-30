//! Helper joints (issue #396, ADR 0114): procedural corrective joints
//! (forearm twist, upper-arm counter-twist, elbow/knee/wrist/shoulder volume)
//! evaluated in [`trino_core`] after the animation graph, layers and foot IK.
//!
//! A helper joint is an ordinary joint in the model's `SKEL` that clips leave
//! at rest. Its rule lives in TMDL `HLPR` and runs from the posed world
//! matrices (so foot IK that bent a knee past the clip drives the knee's
//! helper too). Two kinds:
//!
//! - **Twist**: swing-twist decomposition of `from`'s local rotation relative
//!   to its rest pose about one local axis (`X`, `Y`, `Z`), applying `share`
//!   of that twist to the helper's local rest rotation.
//! - **Bend**: angle of `from`'s local rotation relative to rest, looked up
//!   piecewise-linearly in an offset table (and optional scale table) and
//!   applied in the helper's parent's local space.
//!
//! Poses pushed by matrix ([`crate::Renderer::push_joint_pose`], ADR 0078)
//! bypass this pass: the game wrote every joint itself. Models without `HLPR`
//! pay one empty-slice check per pose and produce bit-identical results.
//!
//! On the N64 (`target_os = "none"`) the parser and solver are compiled out
//! completely so the base console pays zero bytes of code or layout.

/// Most helper rules one model may bake (`HLPR`).
pub const MAX_HELPERS: usize = 64;

/// Most `(angle, vec3)` entries in a bend rule's offset or scale table.
pub const MAX_BEND_KEYS: usize = 16;

/// Axis a twist helper extracts around (`HLPR` wire byte).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum TwistAxis {
    X = 0,
    Y = 1,
    Z = 2,
}

impl TwistAxis {
    pub const fn from_byte(b: u8) -> Option<TwistAxis> {
        match b {
            0 => Some(TwistAxis::X),
            1 => Some(TwistAxis::Y),
            2 => Some(TwistAxis::Z),
            _ => None,
        }
    }

    pub fn parse(s: &str) -> Option<TwistAxis> {
        match s {
            "x" | "X" => Some(TwistAxis::X),
            "y" | "Y" => Some(TwistAxis::Y),
            "z" | "Z" => Some(TwistAxis::Z),
            _ => None,
        }
    }
}

/// Wire tag of a twist rule in `HLPR`.
pub const KIND_TWIST: u8 = 0;
/// Wire tag of a bend rule in `HLPR`.
pub const KIND_BEND: u8 = 1;
/// Bend flags bit 0: a scale table follows the offset table.
pub const BEND_FLAG_SCALE: u8 = 1;

#[cfg(not(target_os = "none"))]
mod imp {
    use super::*;
    use crate::anim::{rd_f32, rd_u32};
    use crate::math::Vec3;
    use crate::math3d::{Mat34, Quat, quat_from_basis};
    use crate::render3d::POSE_JOINTS;

    const JOINT_BYTES: usize = 4 + 12 * 4 + 10 * 4;

    /// Validate an `HLPR` section body for a skeleton of `joints` joints.
    #[inline(never)]
    #[cfg_attr(target_os = "horizon", optimize(size))]
    pub fn check(body: &[u8], joints: usize) -> bool {
        if body.len() < 4 {
            return false;
        }
        let count = rd_u32(body, 0) as usize;
        if count > MAX_HELPERS {
            return false;
        }
        let mut targets = [false; POSE_JOINTS];
        let mut sources = [false; POSE_JOINTS];
        let mut at = 4usize;
        for _ in 0..count {
            if body.len() - at < 3 {
                return false;
            }
            let kind = body[at];
            let target = body[at + 1] as usize;
            let from = body[at + 2] as usize;
            if target >= joints || from >= joints || target == from || targets[target] {
                return false;
            }
            targets[target] = true;
            sources[from] = true;
            match kind {
                KIND_TWIST => {
                    if body.len() - at < 8 {
                        return false;
                    }
                    if TwistAxis::from_byte(body[at + 3]).is_none() {
                        return false;
                    }
                    let share = rd_f32(body, at + 4);
                    if !share.is_finite() {
                        return false;
                    }
                    at += 8;
                }
                KIND_BEND => {
                    if body.len() - at < 6 {
                        return false;
                    }
                    let flags = body[at + 3];
                    let pos_n = body[at + 4] as usize;
                    let scale_n = body[at + 5] as usize;
                    if flags & !BEND_FLAG_SCALE != 0 {
                        return false;
                    }
                    if pos_n == 0 || pos_n > MAX_BEND_KEYS {
                        return false;
                    }
                    let has_scale = flags & BEND_FLAG_SCALE != 0;
                    if (!has_scale && scale_n != 0)
                        || (has_scale && (scale_n == 0 || scale_n > MAX_BEND_KEYS))
                    {
                        return false;
                    }
                    at += 6;
                    let Some(pos_bytes) = pos_n.checked_mul(16) else {
                        return false;
                    };
                    let Some(scale_bytes) = scale_n.checked_mul(16) else {
                        return false;
                    };
                    let Some(total) = pos_bytes.checked_add(scale_bytes) else {
                        return false;
                    };
                    if body.len() - at < total {
                        return false;
                    }
                    if !check_table(&body[at..at + pos_bytes], pos_n) {
                        return false;
                    }
                    at += pos_bytes;
                    if scale_n > 0 && !check_table(&body[at..at + scale_bytes], scale_n) {
                        return false;
                    }
                    at += scale_bytes;
                }
                _ => return false,
            }
        }
        if at != body.len() {
            return false;
        }
        // Reject any `from` that is itself driven by a helper rule.
        !(0..joints).any(|j| targets[j] && sources[j])
    }

    fn check_table(bytes: &[u8], count: usize) -> bool {
        let mut prev = -1.0f32;
        for i in 0..count {
            let off = i * 16;
            let ang = rd_f32(bytes, off);
            let x = rd_f32(bytes, off + 4);
            let y = rd_f32(bytes, off + 8);
            let z = rd_f32(bytes, off + 12);
            if !ang.is_finite() || !x.is_finite() || !y.is_finite() || !z.is_finite() {
                return false;
            }
            if ang < 0.0 || (i > 0 && ang <= prev) {
                return false;
            }
            prev = ang;
        }
        true
    }

    /// Number of rules in a validated `HLPR` body.
    pub fn count(body: &[u8]) -> usize {
        if body.len() < 4 {
            0
        } else {
            rd_u32(body, 0) as usize
        }
    }

    /// Inverse of an affine 3x4 matrix (identity if singular).
    #[cfg_attr(target_os = "horizon", optimize(size))]
    pub(crate) fn mat34_inverse(m: &Mat34) -> Mat34 {
        let a = &m.m;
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

    /// Extract the rotation of an affine matrix as a unit quaternion, using
    /// the core's accurate deterministic `trig::sqrt`.
    #[cfg_attr(target_os = "horizon", optimize(size))]
    pub(crate) fn quat_from_mat34(m: &Mat34) -> Quat {
        let unit = |c: usize| {
            let v = Vec3::new(m.m[0][c], m.m[1][c], m.m[2][c]);
            let len = crate::trig::sqrt(v.dot(v));
            if len > 1e-9 {
                v * (1.0 / len)
            } else {
                match c {
                    0 => Vec3::new(1.0, 0.0, 0.0),
                    1 => Vec3::new(0.0, 1.0, 0.0),
                    _ => Vec3::new(0.0, 0.0, 1.0),
                }
            }
        };
        let (mut x, y, z) = (unit(0), unit(1), unit(2));
        if x.cross(y).dot(z) < 0.0 {
            x = x * -1.0;
        }
        quat_from_basis(x, y, z)
    }

    #[inline]
    fn unit_quat(q: Quat) -> Quat {
        let len = crate::trig::sqrt(q.dot(q));
        if len > 1e-12 {
            let inv = 1.0 / len;
            Quat::new(q.x * inv, q.y * inv, q.z * inv, q.w * inv)
        } else {
            Quat::IDENTITY
        }
    }

    #[inline]
    fn rd_trs(skel_joints: &[u8], j: usize) -> (Vec3, Quat, Vec3) {
        let at = j * JOINT_BYTES + 4 + 48;
        (
            Vec3::new(
                rd_f32(skel_joints, at),
                rd_f32(skel_joints, at + 4),
                rd_f32(skel_joints, at + 8),
            ),
            Quat::new(
                rd_f32(skel_joints, at + 12),
                rd_f32(skel_joints, at + 16),
                rd_f32(skel_joints, at + 20),
                rd_f32(skel_joints, at + 24),
            ),
            Vec3::new(
                rd_f32(skel_joints, at + 28),
                rd_f32(skel_joints, at + 32),
                rd_f32(skel_joints, at + 36),
            ),
        )
    }

    #[inline]
    fn parent_of(skel_joints: &[u8], j: usize) -> Option<usize> {
        let p = rd_u32(skel_joints, j * JOINT_BYTES) as i32;
        (p >= 0 && (p as usize) < j).then_some(p as usize)
    }

    /// Piecewise-linear lookup in a validated `[angle_rad, x, y, z]` table.
    fn sample_table(bytes: &[u8], count: usize, angle: f32) -> Vec3 {
        let key = |i: usize| {
            let off = i * 16;
            (
                rd_f32(bytes, off),
                Vec3::new(
                    rd_f32(bytes, off + 4),
                    rd_f32(bytes, off + 8),
                    rd_f32(bytes, off + 12),
                ),
            )
        };
        let (a0, v0) = key(0);
        if count == 1 || angle <= a0 {
            return v0;
        }
        let (mut prev_a, mut prev_v) = (a0, v0);
        for i in 1..count {
            let (cur_a, cur_v) = key(i);
            if angle <= cur_a {
                let span = cur_a - prev_a;
                let t = if span > 1e-12 {
                    (angle - prev_a) / span
                } else {
                    0.0
                };
                return prev_v + (cur_v - prev_v) * t;
            }
            prev_a = cur_a;
            prev_v = cur_v;
        }
        prev_v
    }

    /// Evaluate every helper rule in `helpers` on the posed model-space joint
    /// matrices `world`. Called out of line at the end of both `pose_world`
    /// and `pose_world_layered` (after graph, layers and foot IK).
    #[inline(never)]
    #[cfg_attr(target_os = "horizon", optimize(size))]
    pub(crate) fn solve(
        world: &mut [Mat34],
        skel_joints: &[u8],
        joint_count: usize,
        helpers: &[u8],
    ) {
        let n = count(helpers);
        let mut at = 4usize;
        for _ in 0..n {
            let kind = helpers[at];
            let target = helpers[at + 1] as usize;
            let from = helpers[at + 2] as usize;

            // `from`'s local rotation relative to its rest pose, derived from
            // the world matrices so foot IK and layers are both seen.
            let from_parent = parent_of(skel_joints, from).map_or(Mat34::IDENTITY, |p| world[p]);
            let from_local = mat34_inverse(&from_parent).mul(&world[from]);
            let q_local = quat_from_mat34(&from_local);
            let (_, rest_q_from, _) = rd_trs(skel_joints, from);
            let mut q_rel = unit_quat(rest_q_from.conjugate() * q_local);
            if q_rel.w < 0.0 {
                q_rel = Quat::new(-q_rel.x, -q_rel.y, -q_rel.z, -q_rel.w);
            }

            let (rest_t, rest_q, rest_s) = rd_trs(skel_joints, target);
            let new_local = match kind {
                KIND_TWIST => {
                    let axis = helpers[at + 3];
                    let share = rd_f32(helpers, at + 4);
                    at += 8;
                    let (p, u) = match axis {
                        0 => (q_rel.x, Vec3::new(1.0, 0.0, 0.0)),
                        1 => (q_rel.y, Vec3::new(0.0, 1.0, 0.0)),
                        _ => (q_rel.z, Vec3::new(0.0, 0.0, 1.0)),
                    };
                    // Swing-twist angle around `u` (in [-pi, pi] since w >= 0).
                    let theta = 2.0 * crate::trig::atan2(p, q_rel.w);
                    let q_twist = Quat::angle_axis(theta * share, u);
                    Mat34::from_trs(rest_t, unit_quat(rest_q * q_twist), rest_s)
                }
                KIND_BEND => {
                    let pos_n = helpers[at + 4] as usize;
                    let scale_n = helpers[at + 5] as usize;
                    at += 6;
                    let pos_bytes = pos_n * 16;
                    let pos_slice = &helpers[at..at + pos_bytes];
                    at += pos_bytes;
                    let scale_bytes = scale_n * 16;
                    let scale_slice = &helpers[at..at + scale_bytes];
                    at += scale_bytes;

                    let v = crate::trig::sqrt(
                        q_rel.x * q_rel.x + q_rel.y * q_rel.y + q_rel.z * q_rel.z,
                    );
                    let angle = 2.0 * crate::trig::atan2(v, q_rel.w);
                    let offset = sample_table(pos_slice, pos_n, angle);
                    let sm = if scale_n > 0 {
                        sample_table(scale_slice, scale_n, angle)
                    } else {
                        Vec3::ONE
                    };
                    Mat34::from_trs(
                        rest_t + offset,
                        rest_q,
                        Vec3::new(rest_s.x * sm.x, rest_s.y * sm.y, rest_s.z * sm.z),
                    )
                }
                _ => break,
            };

            let target_parent =
                parent_of(skel_joints, target).map_or(Mat34::IDENTITY, |p| world[p]);
            let old_world = world[target];
            let new_world = target_parent.mul(&new_local);
            world[target] = new_world;

            // Propagate to any descendants of `target`.
            if ((target + 1)..joint_count).any(|d| parent_of(skel_joints, d) == Some(target)) {
                let delta = new_world.mul(&mat34_inverse(&old_world));
                let mut inside = [false; POSE_JOINTS];
                inside[target] = true;
                for d in (target + 1)..joint_count {
                    if let Some(p) = parent_of(skel_joints, d)
                        && inside[p]
                    {
                        inside[d] = true;
                        world[d] = delta.mul(&world[d]);
                    }
                }
            }
        }
    }
}

#[cfg(not(target_os = "none"))]
pub use imp::{check, count};
#[cfg(not(target_os = "none"))]
#[allow(unused_imports)]
pub(crate) use imp::{mat34_inverse, quat_from_mat34, solve};
