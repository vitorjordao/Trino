//! One draw's sway in the wind (issue #374, ADR 0130): what the CPU paths and
//! the shadow casters do with [`trino_core::wind`], as `mesh_vertex` does it
//! (`shaders_tnl.wgsl`).

use trino_core::render3d::Mesh;
use trino_core::wind::WindFrame;
use trino_core::{Mat34, Vec3};

/// The wind of a draw: the frame's, and how much the draw moves with it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sway {
    pub frame: WindFrame,
    /// 1..=15 ([`trino_core::wind::sway_steps`]).
    pub steps: u8,
}

/// Where a matrix puts the mesh's own origin: a plant's root.
pub fn root_of(matrix: &Mat34) -> Vec3 {
    Vec3::new(matrix.m[0][3], matrix.m[1][3], matrix.m[2][3])
}

impl Sway {
    /// The world position `p` of a vertex of the draw rooted at `root`,
    /// moved.
    pub fn moved(&self, root: Vec3, p: [f32; 3]) -> [f32; 3] {
        let w = Vec3::new(p[0], p[1], p[2]);
        let w = w + self.frame.sway(root, w, self.steps);
        [w.x, w.y, w.z]
    }

    /// [`Self::moved`] for a vertex with a flutter mask.
    pub fn moved_leaf(&self, root: Vec3, p: [f32; 3], leaf: Option<u8>) -> [f32; 3] {
        let w = Vec3::new(p[0], p[1], p[2]);
        let w = w + self.frame.sway_leaf(root, w, self.steps, leaf);
        [w.x, w.y, w.z]
    }

    /// All that moves a caster, for a shadow map kept from frame to frame.
    pub fn state(&self, out: &mut Vec<u32>) {
        out.extend(self.frame.rows().iter().flatten().map(|v| v.to_bits()));
        out.push(self.steps as u32);
    }

    /// `mesh` with the sphere of all the places the wind takes it. (Who reads
    /// a sphere takes it by the matrix's longest axis.)
    pub fn bounds<'a>(&self, mesh: Mesh<'a>, matrix: &Mat34) -> Mesh<'a> {
        let Some((c, r)) = mesh.bounds() else {
            return mesh;
        };
        let s = matrix.axis_scales_sq();
        let longest = s.x.max(s.y).max(s.z).sqrt().max(1e-6);
        let height = matrix.transform_point(c).y + r * longest - root_of(matrix).y;
        mesh.reaching(self.frame.reach(height) / longest)
    }

    /// `mesh` with its vertices where the wind takes them, in its own space:
    /// the positions in `out`. Normals stay the rest pose's, as on the GPU.
    /// `root`: [`root_of`] the draw's matrix, which `matrix` may not be (a
    /// stretched or mirrored mesh is in the world by now).
    pub fn mesh<'a>(
        &self,
        mesh: Mesh<'a>,
        matrix: &Mat34,
        root: Vec3,
        out: &'a mut Vec<[u8; 12]>,
    ) -> Mesh<'a> {
        let axis = |i: usize| Vec3::new(matrix.m[0][i], matrix.m[1][i], matrix.m[2][i]);
        if axis(0).dot(axis(1).cross(axis(2))) == 0.0 {
            return mesh;
        }
        let back = matrix.inverse();
        out.clear();
        let mut reach = 0.0f32;
        out.extend((0..mesh.vertex_count).map(|i| {
            let p = mesh.position(i);
            let w = matrix.transform_point(p);
            let d = self.frame.sway_leaf(root, w, self.steps, mesh.flutter(i));
            let d = back.transform_dir(d);
            reach = reach.max(d.dot(d).sqrt());
            let p = p + d;
            let mut bytes = [0u8; 12];
            bytes[0..4].copy_from_slice(&p.x.to_le_bytes());
            bytes[4..8].copy_from_slice(&p.y.to_le_bytes());
            bytes[8..12].copy_from_slice(&p.z.to_le_bytes());
            bytes
        }));
        mesh.with_positions(out, reach).unwrap_or(mesh)
    }
}
