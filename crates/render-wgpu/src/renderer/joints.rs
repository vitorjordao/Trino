//! The frame's poses the game gave as matrices
//! ([`trino_core::Renderer::push_joint_pose`], ADR 0078): a table beside the
//! layered poses', named by the same `AnimRef::pose` slot from
//! [`AnimRef::JOINTS`] up. Every place that builds a mesh to pose attaches
//! its draw's entry ([`JointPoses::pose`]), so the GPU's joint block, the CPU
//! T&L, the shadow map, the markers and the cull all see one pose.

use std::collections::HashMap;

use trino_core::anim::AnimPose;
use trino_core::render3d::{Mesh, PoseCacheEntry, box_sphere, posed_sphere};
use trino_core::{AnimRef, ClipId, Mat34, Vec3};

/// A joint's box ([`Mesh::joint_reach`]).
type Reach = Option<(Vec3, Vec3)>;

struct Entry {
    model: u32,
    first: usize,
    count: usize,
    sphere: (Vec3, f32),
}

#[derive(Default)]
pub(super) struct JointPoses {
    entries: Vec<Entry>,
    /// Every entry's matrices, back to back.
    joints: Vec<Mat34>,
    /// Each posed model's joints' boxes, kept while it stays loaded.
    reach: HashMap<u32, Vec<Reach>>,
}

/// What poses a frame's meshes: the layered poses' table with its cache, and
/// the poses given as matrices.
#[derive(Clone, Copy)]
pub(super) struct Poses<'a> {
    pub layered: &'a [AnimPose],
    pub cache: &'a [PoseCacheEntry],
    pub joints: &'a JointPoses,
}

impl<'a> Poses<'a> {
    /// `mesh`, a draw of `model` with `anim`, able to pose it.
    pub fn attach(self, mesh: Mesh<'a>, model: u32, anim: Option<AnimRef>) -> Mesh<'a> {
        let mesh = mesh.with_poses(self.layered).with_pose_cache(self.cache);
        self.joints.pose(mesh, model, anim)
    }
}

impl JointPoses {
    pub fn begin_frame(&mut self) {
        self.entries.clear();
        self.joints.clear();
    }

    /// Model `model` was replaced or dropped.
    pub fn forget(&mut self, model: u32) {
        self.reach.remove(&model);
    }

    /// See [`trino_core::Renderer::push_joint_pose`]: `mesh` is `model`'s.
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
        if count == 0
            || joints.len() != count
            || !joints
                .iter()
                .flat_map(|m| m.m.as_flattened())
                .all(|v| v.is_finite())
        {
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
            ..AnimRef::new(ClipId(0), 0.0)
        })
    }

    /// `mesh`, a draw of `model` with `anim`, in the pose its slot names
    /// (this frame's, of this model; else as it was).
    pub fn pose<'a>(&'a self, mesh: Mesh<'a>, model: u32, anim: Option<AnimRef>) -> Mesh<'a> {
        let entry = anim
            .and_then(|a| a.pose.checked_sub(AnimRef::JOINTS))
            .and_then(|k| self.entries.get(k as usize))
            .filter(|e| e.model == model);
        match entry {
            Some(e) => mesh.with_joints(&self.joints[e.first..e.first + e.count], e.sphere),
            None => mesh,
        }
    }
}
