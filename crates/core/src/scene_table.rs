//! What some nodes of a scene carry, in tables of their own: the particle
//! effects and the cameras (issue #339, ADR 0107).
//!
//! A [`SceneNode`](crate::SceneNode) does not say that it has one: a table
//! lists its records in the order of their nodes, and a scene without any has
//! no table at all. The exported `EFFECTS` and `CAMERAS`, and
//! [`BakedScene::effects`](crate::BakedScene::effects) and
//! [`cameras`](crate::BakedScene::cameras), are the same type:
//!
//! ```ignore
//! for e in level::EFFECTS.iter() {
//!     let id = world.find(level::NODES[e.node as usize].name);
//! }
//! let shot = level::CAMERAS.of(node).map(|c| c.at(&level::NODES[node].matrix));
//! ```

use crate::math::Vec3;
use crate::math3d::{Mat34, sqrt};
use crate::platform::BlobId;
use crate::render3d::Camera3;

/// A record of a [`SceneTable`].
pub trait SceneRecord: Copy + 'static {
    /// Its size in a TSCN.
    const BYTES: usize;
    /// The node that carries it: the index `BakedScene::node` and the exported
    /// `NODES` share.
    fn node(&self) -> u32;
    /// The record `b` ([`Self::BYTES`] long) holds.
    fn read(b: &[u8]) -> Self;
    /// Whether the numbers of a record are ones a bake writes.
    fn is_whole(b: &[u8]) -> bool;
}

/// The records of a scene, ascending by node, one per node: exported code's or
/// a baked blob's.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SceneTable<T: 'static> {
    List(&'static [T]),
    Packed(&'static [u8]),
}

/// The particle effects of a scene.
pub type SceneEffects = SceneTable<SceneEffect>;
/// The cameras of a scene (its own first camera is the environment's).
pub type SceneCameras = SceneTable<SceneCamera>;

impl<T: SceneRecord> SceneTable<T> {
    pub const NONE: Self = SceneTable::List(&[]);

    pub fn len(&self) -> usize {
        match self {
            SceneTable::List(l) => l.len(),
            SceneTable::Packed(b) => b.len() / T::BYTES,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Record `i`, `None` past the end.
    pub fn get(&self, i: usize) -> Option<T> {
        match self {
            SceneTable::List(l) => l.get(i).copied(),
            SceneTable::Packed(b) => {
                let at = i.checked_mul(T::BYTES)?;
                b.get(at..at.checked_add(T::BYTES)?).map(T::read)
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = T> + use<T> {
        let t = *self;
        (0..t.len()).filter_map(move |i| t.get(i))
    }

    /// What node `node` carries.
    pub fn of(&self, node: usize) -> Option<T> {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let r = self.get(mid)?;
            match (r.node() as usize).cmp(&node) {
                core::cmp::Ordering::Equal => return Some(r),
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }
}

/// The records of a section (`u32 count`, then the records), none when it is
/// damaged.
pub(crate) fn section_records<T: SceneRecord>(data: &'static [u8]) -> SceneTable<T> {
    SceneTable::Packed(records::<T>(data).unwrap_or(&[]))
}

fn records<T: SceneRecord>(data: &[u8]) -> Option<&[u8]> {
    let (head, records) = data.split_first_chunk::<4>()?;
    let want = (u32::from_le_bytes(*head) as usize).checked_mul(T::BYTES);
    (want == Some(records.len())).then_some(records)
}

/// Whether a section is one the bake writes: a record per node at most,
/// ascending, of the scene's nodes, each with sound numbers. An empty one
/// (`data` of no bytes) is a scene without any.
pub(crate) fn section_is_whole<T: SceneRecord>(data: &[u8], node_count: usize) -> bool {
    if data.is_empty() {
        return true;
    }
    let mut next = 0;
    records::<T>(data).is_some_and(|r| {
        !r.is_empty()
            && r.chunks_exact(T::BYTES).all(|b| {
                let node = T::read(b).node();
                let placed = node >= next && (node as usize) < node_count;
                next = node.saturating_add(1);
                placed && T::is_whole(b)
            })
    })
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// A particle effect a node carries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SceneEffect {
    pub node: u32,
    /// `particles/<name>`: its `TPFX` ([`crate::particles::Effect::parse`]).
    pub effect: BlobId,
    /// Whether it plays from the start; one that doesn't waits for the game.
    pub playing: bool,
}

/// Bytes of an effect in a TSCN: `u32` node, `u32` blob, `u8` playing, 3 zeros.
pub const SCENE_EFFECT_BYTES: usize = 12;

impl SceneEffect {
    pub fn to_bytes(&self) -> [u8; SCENE_EFFECT_BYTES] {
        let mut b = [0; SCENE_EFFECT_BYTES];
        b[..4].copy_from_slice(&self.node.to_le_bytes());
        b[4..8].copy_from_slice(&self.effect.0.to_le_bytes());
        b[8] = self.playing as u8;
        b
    }
}

impl SceneRecord for SceneEffect {
    const BYTES: usize = SCENE_EFFECT_BYTES;

    fn node(&self) -> u32 {
        self.node
    }

    fn read(b: &[u8]) -> Self {
        SceneEffect {
            node: word(b, 0),
            effect: BlobId(word(b, 4)),
            playing: b[8] != 0,
        }
    }

    fn is_whole(b: &[u8]) -> bool {
        b[8] <= 1 && b[9..12] == [0; 3]
    }
}

/// A camera a node carries: at the node's origin, looking along its +Z with
/// its +Y up. A scale of the node changes nothing, a mirror or a flattened axis
/// neither ([`ParticleSystem::place`](crate::particles::ParticleSystem::place)
/// has the rule).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SceneCamera {
    pub node: u32,
    /// Vertical field of view, radians.
    pub fov_y: f32,
    /// [`Camera3::near`].
    pub near: f32,
    /// How far it shows things, 0 for no end. The engine has no far plane: a
    /// game leaves out what [`Self::reaches`] says is past it.
    pub far: f32,
}

/// Bytes of a camera in a TSCN: `u32` node, then `f32` field of view, near and
/// far.
pub const SCENE_CAMERA_BYTES: usize = 16;

impl SceneCamera {
    /// The view of a node at world matrix `m`.
    pub fn at(&self, m: &Mat34) -> Camera3 {
        let eye = m.transform_point(Vec3::ZERO);
        let [_, up, forward] = m.turned_axes();
        // (As far as the eye is from the origin: next to a large coordinate a
        // point one meter ahead has no bits left for the direction.)
        let ahead = 1.0 + sqrt(eye.dot(eye));
        Camera3 {
            eye,
            target: eye + forward * ahead,
            fov_y: self.fov_y,
            up,
            near: self.near,
        }
    }

    /// Whether some of a ball in the world is nearer than [`Self::far`], seen
    /// from a node at `m`.
    pub fn reaches(&self, m: &Mat34, center: Vec3, radius: f32) -> bool {
        if self.far <= 0.0 {
            return true;
        }
        // (A game asks this of every model: the +Z alone, unless it is flat.)
        let mut forward = m.transform_dir(Vec3::new(0.0, 0.0, 1.0)).normalized();
        if forward == Vec3::ZERO {
            forward = m.turned_axes()[2];
        }
        let depth = (center - m.transform_point(Vec3::ZERO)).dot(forward);
        depth - radius <= self.far
    }

    pub fn to_bytes(&self) -> [u8; SCENE_CAMERA_BYTES] {
        let mut b = [0; SCENE_CAMERA_BYTES];
        b[..4].copy_from_slice(&self.node.to_le_bytes());
        for (at, v) in [(4, self.fov_y), (8, self.near), (12, self.far)] {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }
}

impl SceneRecord for SceneCamera {
    const BYTES: usize = SCENE_CAMERA_BYTES;

    fn node(&self) -> u32 {
        self.node
    }

    fn read(b: &[u8]) -> Self {
        let f = |at: usize| f32::from_bits(word(b, at));
        SceneCamera {
            node: word(b, 0),
            fov_y: f(4),
            near: f(8),
            far: f(12),
        }
    }

    fn is_whole(b: &[u8]) -> bool {
        let c = Self::read(b);
        c.fov_y > 0.0
            && c.fov_y < core::f32::consts::PI
            && (Camera3::NEAR_MIN..=Camera3::NEAR_MAX).contains(&c.near)
            && c.far >= 0.0
            && c.far.is_finite()
    }
}
