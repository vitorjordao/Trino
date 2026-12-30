//! The frame's poses the game gave as matrices
//! ([`trino_core::Renderer::push_joint_pose`], ADR 0078 and 0114): what the PC
//! has in `renderer/joints.rs`, here for the CPU T&L alone. A pose stays
//! until the next `begin_frame`, so both eyes' replays draw it.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

use trino_core::render3d::{Mesh, box_sphere, posed_sphere};
use trino_core::{AnimBlend, AnimRef, ClipId, Mat34, Vec3};

/// Per joint, the box of what it moves ([`Mesh::joint_reach`]).
type Reach = Vec<Option<(Vec3, Vec3)>>;

struct Entry {
    model: u32,
    first: usize,
    count: usize,
    sphere: (Vec3, f32),
}

#[derive(Default)]
pub struct JointPoses {
    entries: Vec<Entry>,
    /// Every entry's matrices, back to back.
    joints: Vec<Mat34>,
    /// Kept while the model stays loaded.
    reach: BTreeMap<u32, Reach>,
    /// This frame's mark: an answer carries it in [`AnimRef::over`]'s clip,
    /// which nothing reads at weight 0, so one kept past its frame is known.
    frame: u32,
}

impl JointPoses {
    pub fn begin_frame(&mut self) {
        self.entries.clear();
        self.joints.clear();
        self.frame = self.frame.wrapping_add(1);
    }

    /// Model `model` was replaced or dropped.
    pub fn forget(&mut self, model: u32) {
        self.reach.remove(&model);
    }

    /// See [`trino_core::Renderer::push_joint_pose`]: `mesh` is `model`'s.
    #[cfg_attr(target_os = "horizon", optimize(size))]
    pub fn push(
        &mut self,
        model: u32,
        mesh: &Mesh<'_>,
        joints: &[Mat34],
        bounds: Option<(Vec3, Vec3)>,
    ) -> Option<AnimRef> {
        let count = mesh.joint_count();
        let slot = u16::try_from(self.entries.len()).ok()?;
        let pose = AnimRef::JOINTS.checked_add(slot)?;
        let finite = |m: &Mat34| m.m.as_flattened().iter().all(|v| v.is_finite());
        if count == 0 || joints.len() != count || !joints.iter().all(finite) {
            return None;
        }
        let sphere = match bounds {
            Some((lo, hi)) => box_sphere(lo, hi),
            None => {
                let reach = self.reach.entry(model).or_insert_with(|| {
                    let mut r = vec![None; count];
                    mesh.joint_reach(&mut r);
                    r
                });
                posed_sphere(reach, joints).unwrap_or((Vec3::ZERO, 0.0))
            }
        };
        // Also what a huge matrix overflows to.
        let (c, r) = sphere;
        if ![c.x, c.y, c.z, r].iter().all(|v| v.is_finite()) {
            return None;
        }
        self.entries.push(Entry {
            model,
            first: self.joints.len(),
            count,
            sphere,
        });
        self.joints.extend_from_slice(joints);
        Some(AnimRef {
            pose,
            over: AnimBlend {
                clip: ClipId(self.frame),
                ..AnimBlend::NONE
            },
            ..AnimRef::new(ClipId(0), 0.0)
        })
    }

    /// `mesh`, a draw of `model` with `anim`, in the pose its slot names: this
    /// frame's, of this model; else as it was, at rest.
    pub fn pose<'a>(&'a self, mesh: Mesh<'a>, model: u32, anim: Option<AnimRef>) -> Mesh<'a> {
        let entry = anim.and_then(|a| {
            let e = self
                .entries
                .get(a.pose.checked_sub(AnimRef::JOINTS)? as usize)?;
            (e.model == model && a.over.clip.0 == self.frame).then_some(e)
        });
        match entry {
            Some(e) => mesh.with_joints(&self.joints[e.first..e.first + e.count], e.sphere),
            None => mesh,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::render3d::POSE_JOINTS;

    /// Two joints 1 m apart, a triangle on each.
    fn two_joints() -> Vec<u8> {
        let mut b = Vec::new();
        let put = |b: &mut Vec<u8>, v: &[f32]| {
            for v in v {
                b.extend_from_slice(&v.to_le_bytes());
            }
        };
        b.extend_from_slice(b"TMDL");
        b.extend_from_slice(&6u32.to_le_bytes());
        b.extend_from_slice(&6u32.to_le_bytes());
        for j in 0..2 {
            for (x, y) in [(0.0, 0.0), (0.1, 0.0), (0.0, 0.1)] {
                put(&mut b, &[x, y + j as f32, 0.0]);
            }
        }
        for _ in 0..6 {
            put(&mut b, &[0.0, 0.0, 1.0]);
        }
        b.extend_from_slice(&[255; 24]);
        for i in 0..6u16 {
            b.extend_from_slice(&i.to_le_bytes());
        }
        let mut skel = vec![2, 0, 0, 0, 0, 0, 0, 1, 1, 1];
        for (parent, y) in [(-1i32, 0.0f32), (0, 1.0)] {
            skel.extend_from_slice(&parent.to_le_bytes());
            put(&mut skel, &[1.0, 0.0, 0.0, 0.0]);
            put(&mut skel, &[0.0, 1.0, 0.0, -y]);
            put(&mut skel, &[0.0, 0.0, 1.0, 0.0]);
            put(&mut skel, &[0.0, y, 0.0]);
            put(&mut skel, &[0.0, 0.0, 0.0, 1.0]);
            put(&mut skel, &[1.0, 1.0, 1.0]);
        }
        b.extend_from_slice(b"SKEL");
        b.extend_from_slice(&(skel.len() as u32).to_le_bytes());
        b.extend_from_slice(&skel);
        b
    }

    fn moved(x: f32) -> [Mat34; 2] {
        let mut m = [Mat34::IDENTITY; 2];
        m[1].m[0][3] = x;
        m[1].m[1][3] = 1.0;
        m
    }

    #[test]
    fn a_pose_is_its_models_for_its_frame() {
        let blob = two_joints();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let mut t = JointPoses::default();
        t.begin_frame();
        let at = |t: &JointPoses, model: u32, a: AnimRef| {
            let mut out = [Mat34::IDENTITY; POSE_JOINTS];
            t.pose(mesh, model, Some(a)).pose_world(Some(a), &mut out);
            out[1].m[0][3]
        };
        let a = t.push(7, &mesh, &moved(2.0), None).unwrap();
        let b = t.push(7, &mesh, &moved(3.0), None).unwrap();
        assert_eq!((at(&t, 7, a), at(&t, 7, b)), (2.0, 3.0));
        assert_eq!(at(&t, 8, a), 0.0, "another model's");
        // The bounds went along with the joint.
        let (c, r) = t.pose(mesh, 7, Some(b)).bounds().unwrap();
        assert!(c.x + r > 3.0 && c.x - r < 0.05, "{c:?} {r}");
        // What does not fit is refused, and leaves nothing.
        let mut nan = moved(0.0);
        nan[0].m[2][2] = f32::NAN;
        assert_eq!(t.push(7, &mesh, &nan, None), None);
        assert_eq!(t.push(7, &mesh, &moved(1.0)[..1], None), None);
        assert_eq!(t.push(7, &mesh, &moved(f32::MAX), None), None);
        assert_eq!((t.entries.len(), t.joints.len()), (2, 4));
        // The next frame, the slot is another pose's.
        t.begin_frame();
        t.push(7, &mesh, &moved(5.0), None).unwrap();
        assert_eq!(at(&t, 7, a), 0.0, "kept past its frame");
        // Forgetting a replaced model drops its cached reach.
        assert!(t.reach.contains_key(&7));
        t.forget(7);
        assert!(!t.reach.contains_key(&7));
    }
}
