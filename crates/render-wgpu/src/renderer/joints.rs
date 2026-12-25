//! The frame's poses the game gave as matrices
//! ([`trino_core::Renderer::push_joint_pose`], ADR 0078): a table beside the
//! layered poses', named by the same `AnimRef::pose` slot from
//! [`AnimRef::JOINTS`] up. Every place that builds a mesh to pose attaches
//! its draw's entry ([`JointPoses::pose`]), so the GPU's joint block, the CPU
//! T&L, the shadow map, the markers and the cull all see one pose.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use trino_core::anim::AnimPose;
use trino_core::render3d::{Mesh, PoseCacheEntry, box_sphere, posed_sphere};
use trino_core::{AnimBlend, AnimRef, ClipId, Mat34, Vec3};

/// Frames begun by every renderer of the process, so an answer is one
/// renderer's too.
static FRAMES: AtomicU32 = AtomicU32::new(0);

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
    /// This frame's mark. An answer carries it in [`AnimRef::over`]'s clip,
    /// which nothing reads at weight 0: a slot alone would name whatever
    /// pose sits there in a later frame.
    frame: u32,
    /// The models a refused answer was reported for (drawing threads read
    /// the table).
    refused: Mutex<HashSet<u32>>,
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
        self.frame = FRAMES.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    }

    /// Matrices held.
    pub fn len(&self) -> usize {
        self.joints.len()
    }

    /// Models a refused answer was reported for.
    pub fn refused(&self) -> usize {
        self.refused.lock().map_or(0, |r| r.len())
    }

    /// `model` was drawn with an answer that is not its own of this frame:
    /// said once per model.
    #[cold]
    fn refuse(&self, model: u32) {
        if self.refused.lock().is_ok_and(|mut r| r.insert(model)) {
            eprintln!(
                "[trino] model {model:08x}: drawn at rest, for its `AnimRef` came from a \
                 `push_joint_pose` of another frame or of another model. Push the pose again \
                 every frame, after `begin_frame`."
            );
        }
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
            over: AnimBlend {
                clip: ClipId(self.frame),
                ..AnimBlend::NONE
            },
            ..AnimRef::new(ClipId(0), 0.0)
        })
    }

    /// `mesh`, a draw of `model` with `anim`, in the pose its slot names
    /// (this frame's, of this model; else as it was, and reported).
    pub fn pose<'a>(&'a self, mesh: Mesh<'a>, model: u32, anim: Option<AnimRef>) -> Mesh<'a> {
        let Some((a, slot)) = anim.and_then(|a| Some((a, a.pose.checked_sub(AnimRef::JOINTS)?)))
        else {
            return mesh;
        };
        match self.entries.get(slot as usize) {
            Some(e) if e.model == model && a.over.clip.0 == self.frame => {
                mesh.with_joints(&self.joints[e.first..e.first + e.count], e.sphere)
            }
            _ => {
                self.refuse(model);
                mesh
            }
        }
    }
}
