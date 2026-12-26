//! Draws whose matrix scales unevenly, shears or mirrors (issue #222, ADR
//! 0081): what it takes to light them and to cull their back faces as if the
//! mesh had been baked that way. The GPU path flags the copy
//! (`gpu_tnl::shaped_instance`); the CPU path tessellates the mesh from where
//! its vertices are in the world ([`Placed`]), so the core's T&L, which the
//! consoles share, stays as it is. Every other draw costs the test alone.

use trino_core::math3d::NormalMap;
use trino_core::render3d::Mesh;
use trino_core::{AnimRef, Mat34, POSE_JOINTS, Vec3};

/// What a draw's matrix does to its mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Shape {
    /// The normals go along the inverse transpose.
    pub skewed: bool,
    /// The triangles come out wound the other way.
    pub mirrored: bool,
}

impl Shape {
    /// Of a draw of `mesh` with `matrix`, posed by `anim`.
    pub fn of(mesh: &Mesh, matrix: &Mat34, anim: Option<AnimRef>) -> Shape {
        let mut joints = [Mat34::IDENTITY; POSE_JOINTS];
        let n = mesh.pose(anim, &mut joints);
        Pose::of(mesh, &joints[..n]).under(mesh, matrix)
    }

    /// Is there anything to do?
    pub fn plain(self) -> bool {
        self == Shape::default()
    }
}

/// What a pose's joints do, before the draw's matrix.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pose {
    skewed: bool,
    mirrored: bool,
}

impl Pose {
    /// A mesh without a skeleton.
    pub const STILL: Pose = Pose {
        skewed: false,
        mirrored: false,
    };

    /// Of the skinning matrices `joints` ([`Mesh::pose`]). A draw has one
    /// winding, so it mirrors when most of its joints do.
    pub fn of(mesh: &Mesh, joints: &[Mat34]) -> Pose {
        let mirrored = joints.iter().filter(|m| m.mirrors()).count();
        Pose {
            skewed: joints.iter().any(|m| mesh.skewed_by(m)),
            mirrored: 2 * mirrored > joints.len(),
        }
    }

    /// The shape of a draw of `mesh` in this pose with `matrix`.
    pub fn under(self, mesh: &Mesh, matrix: &Mat34) -> Shape {
        Shape {
            // (A turned joint takes a box's normals off the matrix's axes.)
            skewed: self.skewed
                || if mesh.joint_count() == 0 {
                    mesh.skewed_by(matrix)
                } else {
                    !matrix.is_uniform()
                },
            mirrored: self.mirrored != matrix.mirrors(),
        }
    }
}

/// A mesh's vertices in the world, for the CPU path.
#[derive(Default)]
pub(super) struct Placed {
    positions: Vec<[u8; 12]>,
    normals: Vec<[u8; 12]>,
    indices: Vec<[u8; 2]>,
    /// The joints in the world, and how each turns normals.
    joints: Vec<Mat34>,
    turns: Vec<NormalMap>,
}

fn bytes(v: Vec3) -> [u8; 12] {
    let mut out = [0; 12];
    for (b, c) in out.as_chunks_mut::<4>().0.iter_mut().zip([v.x, v.y, v.z]) {
        *b = c.to_le_bytes();
    }
    out
}

/// `mesh`'s indices with every triangle wound the other way.
pub(super) fn rewound(mesh: &Mesh) -> Vec<[u8; 2]> {
    let mut out = Vec::new();
    rewind_into(mesh, &mut out);
    out
}

fn rewind_into(mesh: &Mesh, out: &mut Vec<[u8; 2]>) {
    out.clear();
    out.extend((0..mesh.index_count).map(|k| {
        // 0 2 1, 3 5 4, ..
        let k = match k % 3 {
            0 => k,
            1 => k + 1,
            _ => k - 1,
        };
        mesh.index(k).to_le_bytes()
    }));
}

impl Placed {
    /// `mesh` drawn from behind (`Renderer::set_back_faces`): the same
    /// vertices, every triangle wound the other way, so the T&L keeps the
    /// back faces and drops the front ones.
    pub fn seen_from_behind<'b>(&'b mut self, mesh: Mesh<'b>) -> Mesh<'b> {
        rewind_into(&mesh, &mut self.indices);
        mesh.with_indices(&self.indices).unwrap_or(mesh)
    }

    /// `mesh` as `matrix` and the pose `joints` (empty: none) place it, with
    /// its normals square to its surface and its triangles wound to face the
    /// way they did (the other way when `back_faces` are what it draws): a
    /// mesh without a skeleton to draw with the identity.
    pub fn mesh<'b>(
        &'b mut self,
        mesh: Mesh<'b>,
        matrix: &Mat34,
        joints: &[Mat34],
        shape: Shape,
        back_faces: bool,
    ) -> Mesh<'b> {
        self.joints.clear();
        self.joints.extend(joints.iter().map(|j| matrix.mul(j)));
        self.turns.clear();
        if shape.skewed {
            // Once per joint, not per vertex and joint: half the draw.
            let of = if joints.is_empty() {
                core::slice::from_ref(matrix)
            } else {
                &self.joints[..]
            };
            self.turns.extend(of.iter().map(Mat34::normal_map));
        }
        let (world, turns) = (&self.joints[..], &self.turns[..]);
        let count = world.len();
        self.positions.clear();
        self.normals.clear();
        for i in 0..mesh.vertex_count {
            let n = mesh.normal(i);
            let (p, n) = if count == 0 {
                (
                    matrix.transform_point(mesh.position(i)),
                    if shape.skewed {
                        turns[0].apply(n)
                    } else {
                        matrix.transform_dir(n)
                    },
                )
            } else {
                let normal = if shape.skewed {
                    let mut sum = Vec3::ZERO;
                    for (j, w) in mesh.influences(i) {
                        if w != 0.0 {
                            sum += turns[j.min(count - 1)].apply(n) * w;
                        }
                    }
                    sum
                } else {
                    mesh.posed_normal(i, world, count)
                };
                (mesh.posed_position(i, world, count), normal)
            };
            self.positions.push(bytes(p));
            self.normals.push(bytes(n.normalized()));
        }
        self.indices.clear();
        if shape.mirrored != back_faces {
            rewind_into(&mesh, &mut self.indices);
        }
        let bounds = mesh
            .bounds()
            .map(|(c, r)| (matrix.transform_point(c), r * matrix.max_stretch()));
        let placed = mesh
            .with_geometry(&self.positions, &self.normals, bounds)
            .unwrap_or(mesh);
        // (Its own order when the list is empty.)
        placed.with_indices(&self.indices).unwrap_or(placed)
    }
}
