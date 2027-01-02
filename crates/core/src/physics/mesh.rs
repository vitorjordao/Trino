//! Triangle-mesh colliders for static level geometry (issue #66 phase 3):
//! the `TCOL` blob (vertices, triangles and a BVH), written by
//! [`write_tcol`] into a caller buffer (the asset bake, the editor and the
//! tests share it) and read in place by [`MeshCollider`]. A
//! [`MeshInstance`] places one in the world under a matrix; the
//! [`CharacterController`](super::CharacterController) stands on its
//! walkable triangles and is stopped by its steep ones, and rays hit it.
//!
//! ```text
//! magic "TCOL"  u16 version (1)  u16 reserved
//! u32 vertex_count  u32 triangle_count  u32 node_count       (20 bytes)
//! vertices: f32*3                                            (12 bytes each)
//! triangles: u16*3 vertex indices, u16 reserved             (8 bytes each)
//! nodes: f32*3 min, f32*3 max, u32 a, u32 b                  (32 bytes each)
//!   leaf when b's top bit is set: triangles a .. a + (b & 0x7FFF_FFFF);
//!   otherwise children a and b, both after the node (node 0 is the root)
//! ```
//!
//! [`MeshCollider::parse`] validates every index, range and child order up
//! front, so queries never fail and the tree is acyclic.

use super::convex::Convex;
use super::scalar::{Box3, MeshQuery, MeshSupport, Scalar, V3};
use super::{Aabb, CastShape, Penetration, ShapeHit, cast_convex, merge_hit, ray_box};
use crate::math::Vec3;
use crate::math3d::{Mat34, sqrt};

pub const TCOL_MAGIC: &[u8; 4] = b"TCOL";
pub const TCOL_VERSION: u16 = 1;
pub const TCOL_HEADER: usize = 20;
const NODE_BYTES: usize = 32;
pub(crate) const LEAF: u32 = 0x8000_0000;
/// Triangles per BVH leaf.
pub const TCOL_LEAF_TRIS: usize = 4;
/// Deepest tree a query walks (the writer's median splits stay far below).
pub const TCOL_MAX_DEPTH: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TcolError {
    Magic,
    Version(u16),
    Truncated,
    BadIndex,
    BadNode,
    TooDeep,
    /// The writer's output buffer is too small (needed bytes).
    Buffer(usize),
    /// More than 65 535 vertices.
    TooManyVertices,
}

/// Bytes [`write_tcol`] needs for `verts` vertices and `tris` triangles.
pub const fn tcol_bytes(verts: usize, tris: usize) -> usize {
    TCOL_HEADER + verts * 12 + tris * 8 + tcol_max_nodes(tris) * NODE_BYTES
}

const fn tcol_max_nodes(tris: usize) -> usize {
    if tris == 0 { 1 } else { 2 * tris }
}

#[inline]
fn wr_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

#[inline]
fn wr_f32(b: &mut [u8], at: usize, v: f32) {
    wr_u32(b, at, v.to_bits());
}

/// The `N` bytes of a record at `at`, checked once: the field reads below
/// index a fixed array, so they are inlined into the size-optimized readers
/// with no check of their own. (A call and four checks a word were a quarter
/// of a game's update on the N64.)
#[inline(always)]
fn record<const N: usize>(b: &[u8], at: usize) -> &[u8; N] {
    b.get(at..).and_then(<[u8]>::first_chunk).unwrap()
}

#[inline(always)]
fn word<const N: usize>(r: &[u8; N], at: usize) -> u32 {
    u32::from_le_bytes([r[at], r[at + 1], r[at + 2], r[at + 3]])
}

#[inline(always)]
fn float<const N: usize>(r: &[u8; N], at: usize) -> f32 {
    f32::from_bits(word(r, at))
}

#[inline(always)]
fn half<const N: usize>(r: &[u8; N], at: usize) -> u16 {
    u16::from_le_bytes([r[at], r[at + 1]])
}

fn tri_bounds(verts: &[Vec3], t: [u16; 3]) -> Aabb {
    let a = verts[t[0] as usize];
    Aabb::new(a, a)
        .union(&Aabb::new(verts[t[1] as usize], verts[t[1] as usize]))
        .union(&Aabb::new(verts[t[2] as usize], verts[t[2] as usize]))
}

/// Write a `TCOL` blob for `verts` / `tris` into `out` (length from
/// [`tcol_bytes`]), with `order` as scratch (one `u32` per triangle).
/// Returns the bytes written. Deterministic: the same input gives the same
/// bytes on every machine.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn write_tcol(
    verts: &[Vec3],
    tris: &[[u16; 3]],
    order: &mut [u32],
    out: &mut [u8],
) -> Result<usize, TcolError> {
    if verts.len() > u16::MAX as usize {
        return Err(TcolError::TooManyVertices);
    }
    if tris.iter().flatten().any(|&i| i as usize >= verts.len()) {
        return Err(TcolError::BadIndex);
    }
    let need = tcol_bytes(verts.len(), tris.len());
    if out.len() < need || order.len() < tris.len() {
        return Err(TcolError::Buffer(need));
    }
    let order = &mut order[..tris.len()];
    for (i, o) in order.iter_mut().enumerate() {
        *o = i as u32;
    }
    let nodes_at = TCOL_HEADER + verts.len() * 12 + tris.len() * 8;
    let mut nodes = 0usize;
    build_node(verts, tris, order, 0, out, nodes_at, &mut nodes, 0);
    out[..4].copy_from_slice(TCOL_MAGIC);
    out[4..6].copy_from_slice(&TCOL_VERSION.to_le_bytes());
    out[6..8].fill(0);
    wr_u32(out, 8, verts.len() as u32);
    wr_u32(out, 12, tris.len() as u32);
    wr_u32(out, 16, nodes as u32);
    for (i, v) in verts.iter().enumerate() {
        let at = TCOL_HEADER + i * 12;
        wr_f32(out, at, v.x);
        wr_f32(out, at + 4, v.y);
        wr_f32(out, at + 8, v.z);
    }
    let tris_at = TCOL_HEADER + verts.len() * 12;
    for (k, &ti) in order.iter().enumerate() {
        let t = tris[ti as usize];
        let at = tris_at + k * 8;
        out[at..at + 2].copy_from_slice(&t[0].to_le_bytes());
        out[at + 2..at + 4].copy_from_slice(&t[1].to_le_bytes());
        out[at + 4..at + 6].copy_from_slice(&t[2].to_le_bytes());
        out[at + 6..at + 8].fill(0);
    }
    // The node table ends the blob (fewer nodes than the bound is fine).
    Ok(nodes_at + nodes * NODE_BYTES)
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn build_node(
    verts: &[Vec3],
    tris: &[[u16; 3]],
    order: &mut [u32],
    first: usize,
    out: &mut [u8],
    nodes_at: usize,
    count: &mut usize,
    depth: usize,
) -> usize {
    let me = *count;
    *count += 1;
    let at = nodes_at + me * NODE_BYTES;
    let mut bounds = if order.is_empty() {
        Aabb::EMPTY
    } else {
        tri_bounds(verts, tris[order[0] as usize])
    };
    for &t in order.iter() {
        bounds = bounds.union(&tri_bounds(verts, tris[t as usize]));
    }
    let put = |out: &mut [u8], a: u32, b: u32| {
        wr_f32(out, at, bounds.min.x);
        wr_f32(out, at + 4, bounds.min.y);
        wr_f32(out, at + 8, bounds.min.z);
        wr_f32(out, at + 12, bounds.max.x);
        wr_f32(out, at + 16, bounds.max.y);
        wr_f32(out, at + 20, bounds.max.z);
        wr_u32(out, at + 24, a);
        wr_u32(out, at + 28, b);
    };
    if order.len() <= TCOL_LEAF_TRIS || depth + 1 >= TCOL_MAX_DEPTH {
        put(out, first as u32, LEAF | order.len() as u32);
        return me;
    }
    // Split at the median centroid along the widest axis.
    let c = |t: u32| tri_bounds(verts, tris[t as usize]).center();
    let mut cb = Aabb::new(c(order[0]), c(order[0]));
    for &t in order.iter() {
        let p = c(t);
        cb = cb.union(&Aabb::new(p, p));
    }
    let e = cb.max - cb.min;
    let axis = if e.x >= e.y && e.x >= e.z {
        0
    } else if e.y >= e.z {
        1
    } else {
        2
    };
    let key = |t: u32| {
        let p = c(t);
        match axis {
            0 => p.x,
            1 => p.y,
            _ => p.z,
        }
    };
    order.sort_unstable_by(|&a, &b| key(a).total_cmp(&key(b)).then(a.cmp(&b)));
    let mid = order.len() / 2;
    let (lo, hi) = order.split_at_mut(mid);
    let l = build_node(verts, tris, lo, first, out, nodes_at, count, depth + 1);
    let r = build_node(
        verts,
        tris,
        hi,
        first + mid,
        out,
        nodes_at,
        count,
        depth + 1,
    );
    put(out, l as u32, r as u32);
    me
}

/// A parsed `TCOL` blob (borrowed, read in place).
#[derive(Clone, Copy, Debug)]
pub struct MeshCollider<'a> {
    data: &'a [u8],
    verts: usize,
    tris: usize,
    nodes: usize,
}

impl<'a> MeshCollider<'a> {
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn parse(data: &'a [u8]) -> Result<Self, TcolError> {
        let Some(header) = data.first_chunk::<TCOL_HEADER>() else {
            return Err(TcolError::Truncated);
        };
        if &header[..4] != TCOL_MAGIC {
            return Err(TcolError::Magic);
        }
        let v = half(header, 4);
        if v != TCOL_VERSION {
            return Err(TcolError::Version(v));
        }
        let (verts, tris, nodes) = (
            word(header, 8) as usize,
            word(header, 12) as usize,
            word(header, 16) as usize,
        );
        let need = TCOL_HEADER
            .checked_add(verts.checked_mul(12).ok_or(TcolError::Truncated)?)
            .and_then(|n| n.checked_add(tris.checked_mul(8)?))
            .and_then(|n| n.checked_add(nodes.checked_mul(NODE_BYTES)?))
            .ok_or(TcolError::Truncated)?;
        if data.len() < need || nodes == 0 {
            return Err(TcolError::Truncated);
        }
        let m = MeshCollider {
            data,
            verts,
            tris,
            nodes,
        };
        for t in 0..tris {
            if m.tri(t).iter().any(|&i| i as usize >= verts) {
                return Err(TcolError::BadIndex);
            }
        }
        for n in 0..nodes {
            let (_, a, b) = m.node(n);
            if b & LEAF != 0 {
                let count = (b & !LEAF) as usize;
                if (a as usize).checked_add(count).is_none_or(|e| e > tris) {
                    return Err(TcolError::BadNode);
                }
            } else if a as usize <= n
                || b as usize <= n
                || a as usize >= nodes
                || b as usize >= nodes
            {
                return Err(TcolError::BadNode);
            }
        }
        if m.depth_of(0, 0) > TCOL_MAX_DEPTH {
            return Err(TcolError::TooDeep);
        }
        Ok(m)
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn depth_of(&self, n: usize, d: usize) -> usize {
        if d > TCOL_MAX_DEPTH {
            return d;
        }
        let (_, a, b) = self.node(n);
        if b & LEAF != 0 {
            d + 1
        } else {
            self.depth_of(a as usize, d + 1)
                .max(self.depth_of(b as usize, d + 1))
        }
    }

    pub fn vertex_count(&self) -> usize {
        self.verts
    }

    pub fn triangle_count(&self) -> usize {
        self.tris
    }

    pub fn node_count(&self) -> usize {
        self.nodes
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn vertex(&self, i: usize) -> Vec3 {
        let r: &[u8; 12] = record(self.data, TCOL_HEADER + i * 12);
        Vec3::new(float(r, 0), float(r, 4), float(r, 8))
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn tri(&self, t: usize) -> [u16; 3] {
        let r: &[u8; 6] = record(self.data, TCOL_HEADER + self.verts * 12 + t * 8);
        [half(r, 0), half(r, 2), half(r, 4)]
    }

    /// Local bounds of the whole mesh.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn bounds(&self) -> Aabb {
        self.node(0).0
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub(crate) fn node(&self, n: usize) -> (Aabb, u32, u32) {
        let at = TCOL_HEADER + self.verts * 12 + self.tris * 8 + n * NODE_BYTES;
        let r: &[u8; NODE_BYTES] = record(self.data, at);
        (
            Aabb::new(
                Vec3::new(float(r, 0), float(r, 4), float(r, 8)),
                Vec3::new(float(r, 12), float(r, 16), float(r, 20)),
            ),
            word(r, 24),
            word(r, 28),
        )
    }

    /// Visit the triangles whose leaf boxes meet `q` (local space); the
    /// visit stops when `f` returns `false`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn for_each_tri(&self, q: &Aabb, mut f: impl FnMut(usize) -> bool) {
        let mut stack = [0u32; TCOL_MAX_DEPTH + 2];
        let mut sp = 1;
        while sp > 0 {
            sp -= 1;
            let (b, l, r) = self.node(stack[sp] as usize);
            if !touches(&b, q) {
                continue;
            }
            if r & LEAF != 0 {
                for t in l as usize..(l + (r & !LEAF)) as usize {
                    if !f(t) {
                        return;
                    }
                }
            } else {
                stack[sp] = r;
                stack[sp + 1] = l;
                sp += 2;
            }
        }
    }

    /// Nearest hit of a local-space ray: (t, triangle).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn ray(&self, o: Vec3, d: Vec3, max_t: f32) -> Option<(f32, usize)> {
        let mut best: Option<(f32, usize)> = None;
        let mut stack = [0u32; TCOL_MAX_DEPTH + 2];
        let mut sp = 1;
        while sp > 0 {
            sp -= 1;
            let limit = best.map_or(max_t, |b| b.0);
            let (b, l, r) = self.node(stack[sp] as usize);
            let grown = Aabb::new(b.min - Vec3::ONE * 1e-4, b.max + Vec3::ONE * 1e-4);
            if ray_box(o, d, limit, &grown).is_none() {
                continue;
            }
            if r & LEAF != 0 {
                for t in l as usize..(l + (r & !LEAF)) as usize {
                    let [a, b2, c] = self.tri(t);
                    if let Some(h) = ray_tri(
                        o,
                        d,
                        self.vertex(a as usize),
                        self.vertex(b2 as usize),
                        self.vertex(c as usize),
                    ) && h <= limit
                        && best.is_none_or(|(bt, bi)| h < bt || (h == bt && t < bi))
                    {
                        best = Some((h, t));
                    }
                }
            } else {
                stack[sp] = r;
                stack[sp + 1] = l;
                sp += 2;
            }
        }
        best
    }
}

/// Inclusive overlap (a query box touching a leaf still visits it).
#[inline]
fn touches(a: &Aabb, b: &Aabb) -> bool {
    a.min.x <= b.max.x
        && b.min.x <= a.max.x
        && a.min.y <= b.max.y
        && b.min.y <= a.max.y
        && a.min.z <= b.max.z
        && b.min.z <= a.max.z
}

/// Möller–Trumbore, both faces; `t >= 0`.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn ray_tri(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t >= 0.0).then_some(t)
}

/// The inverse of an affine `Mat34` (rotation, scale, translation).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn affine_inverse(m: &Mat34) -> Mat34 {
    let a = &m.m;
    let (m00, m01, m02) = (a[0][0], a[0][1], a[0][2]);
    let (m10, m11, m12) = (a[1][0], a[1][1], a[1][2]);
    let (m20, m21, m22) = (a[2][0], a[2][1], a[2][2]);
    let c00 = m11 * m22 - m12 * m21;
    let c01 = m12 * m20 - m10 * m22;
    let c02 = m10 * m21 - m11 * m20;
    let det = m00 * c00 + m01 * c01 + m02 * c02;
    let inv = if det.abs() < 1e-20 { 0.0 } else { 1.0 / det };
    let r = [
        [
            c00 * inv,
            (m02 * m21 - m01 * m22) * inv,
            (m01 * m12 - m02 * m11) * inv,
        ],
        [
            c01 * inv,
            (m00 * m22 - m02 * m20) * inv,
            (m02 * m10 - m00 * m12) * inv,
        ],
        [
            c02 * inv,
            (m01 * m20 - m00 * m21) * inv,
            (m00 * m11 - m01 * m10) * inv,
        ],
    ];
    let t = Vec3::new(a[0][3], a[1][3], a[2][3]);
    let mut out = [[0.0f32; 4]; 3];
    for i in 0..3 {
        out[i][..3].copy_from_slice(&r[i]);
        out[i][3] = -(r[i][0] * t.x + r[i][1] * t.y + r[i][2] * t.z);
    }
    Mat34 { m: out }
}

/// A [`MeshCollider`] placed in the world.
#[derive(Clone, Copy, Debug)]
pub struct MeshInstance<'a> {
    pub mesh: MeshCollider<'a>,
    pub world: Mat34,
    inv: Mat34,
    /// Layer bits, like a [`Solid`](super::Solid)'s.
    pub layer: u16,
}

/// A ray's hit on a mesh.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct MeshHit {
    pub t: f32,
    pub tri: usize,
    /// World-space face normal, facing the ray.
    pub normal: Vec3,
}

impl<'a> MeshInstance<'a> {
    pub fn new(mesh: MeshCollider<'a>, world: Mat34) -> Self {
        MeshInstance {
            mesh,
            world,
            inv: affine_inverse(&world),
            layer: 1,
        }
    }

    pub fn on_layer(mut self, layer: u16) -> Self {
        self.layer = layer;
        self
    }

    /// World-space corners of triangle `t`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn triangle(&self, t: usize) -> [Vec3; 3] {
        let [a, b, c] = self.mesh.tri(t);
        [
            self.world.transform_point(self.mesh.vertex(a as usize)),
            self.world.transform_point(self.mesh.vertex(b as usize)),
            self.world.transform_point(self.mesh.vertex(c as usize)),
        ]
    }

    /// World bounds.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn bounds(&self) -> Aabb {
        self.mesh.bounds().transformed(&self.world)
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn local_query(&self, q: &Aabb) -> Aabb {
        q.transformed(&self.inv)
    }

    /// Nearest hit of a world ray (`dir` normalized).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_t: f32) -> Option<MeshHit> {
        let o = self.inv.transform_point(origin);
        let d = self.inv.transform_dir(dir);
        let (t, tri) = self.mesh.ray(o, d, max_t)?;
        let [a, b, c] = self.triangle(tri);
        let mut n = (b - a).cross(c - a);
        if n.dot(dir) > 0.0 {
            n = -n;
        }
        Some(MeshHit {
            t,
            tri,
            normal: n.normalized(),
        })
    }

    /// Sweep `shape` (centered at `from`) to `to` against the triangles,
    /// exactly (issue #115): spheres against each triangle's face, edges and
    /// corners, Y-capsules against the triangle extruded by their half
    /// segment, boxes by separating axes. The earliest contact wins, the
    /// lowest triangle on ties; `ShapeHit::index` is the triangle. Equals
    /// [`shape_cast_mesh_scan`] (the brute force), which runs the same
    /// per-triangle test on every triangle.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn shape_cast(&self, shape: CastShape, from: Vec3, to: Vec3) -> Option<ShapeHit> {
        let q = grown(&shape.bounds(from).union(&shape.bounds(to)));
        let mut best = None;
        self.mesh.for_each_tri(&self.local_query(&q), |t| {
            merge_hit(&mut best, cast_tri(shape, from, to, &self.triangle(t), t));
            true
        });
        best
    }

    /// Triangles `shape` centered at `c` overlaps (exactly), ascending by
    /// triangle into `out`; returns how many. Equals
    /// [`overlap_shape_mesh_scan`].
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn overlap_shape(&self, shape: CastShape, c: Vec3, out: &mut [u32]) -> usize {
        let q = grown(&shape.bounds(c));
        let (mut total, mut kept) = (0usize, 0usize);
        self.mesh.for_each_tri(&self.local_query(&q), |t| {
            if tri_overlaps(shape, c, &self.triangle(t)) {
                total += 1;
                kept = insert_lowest_u32(out, kept, t as u32);
            }
            true
        });
        out[..kept].sort_unstable();
        total
    }

    /// The way out of the mesh for `shape` centred `c` (ADR 0035 §19): one
    /// contact, `index` being the triangle. `None` when it overlaps no
    /// triangle. A triangle pushes toward its front. The centre can be in
    /// front of a triangle's plane (a *front* contact) or behind it (the far
    /// side of a closed mesh, or a one-sided one seen from behind), and its
    /// projection on the plane can land on the triangle (a *face* contact)
    /// or off it (an *edge* or corner contact). In this order of
    /// preference: the deepest front face contact (the lowest triangle on
    /// ties); the shallowest behind face contact (the nearest way out of a
    /// closed mesh the centre is inside of); the deepest front edge contact;
    /// the shallowest behind edge one. An edge contact never beats a face
    /// one: the inner face of a concave corner the centre only touches by its
    /// edge would otherwise push a body that is inside the neighbouring
    /// plank deeper into it. Equals [`penetration_mesh_scan`].
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn penetration(&self, shape: CastShape, c: Vec3) -> Option<Penetration> {
        self.penetration_classed(shape, c).map(|(p, _)| p)
    }

    /// [`MeshInstance::penetration`] and whether the contact is a front one
    /// (the centre in front of the triangle's plane): what
    /// [`penetration_meshes`] prefers across meshes.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn penetration_classed(&self, shape: CastShape, c: Vec3) -> Option<(Penetration, bool)> {
        let q = grown(&shape.bounds(c));
        let mut best = MeshPen::default();
        self.mesh.for_each_tri(&self.local_query(&q), |t| {
            best.keep(shape, c, &self.triangle(t), t);
            true
        });
        best.get()
    }

    /// Triangles meeting a world box (tools, overlays): returns how many,
    /// `out` keeps the first ones visited.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn tris_in(&self, q: &Aabb, out: &mut [u32]) -> usize {
        let mut n = 0;
        self.mesh.for_each_tri(&self.local_query(q), |t| {
            if n < out.len() {
                out[n] = t as u32;
            }
            n += 1;
            true
        });
        n
    }
}

/// A query box grown so that the inverse transform's rounding can never
/// drop a triangle the box touches.
fn grown(q: &Aabb) -> Aabb {
    let e = 1e-3 + 1e-5 * (q.max - q.min).dot(Vec3::ONE).abs();
    Aabb::new(q.min - Vec3::ONE * e, q.max + Vec3::ONE * e)
}

/// One triangle (world corners) against a swept shape. A triangle outside
/// the swept bounds (grown a little) cannot be touched: skipped before the
/// exact test, which costs ~100 µs a triangle on the consoles.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn cast_tri(
    shape: CastShape,
    from: Vec3,
    to: Vec3,
    t: &[Vec3; 3],
    index: usize,
) -> Option<ShapeHit> {
    let swept = grown(&shape.bounds(from).union(&shape.bounds(to)));
    if !touches(&swept, &tri_bounds_of(t)) {
        return None;
    }
    cast_convex(shape, from, to, &|seg| Convex::triangle(t, seg), index)
}

fn tri_bounds_of(t: &[Vec3; 3]) -> Aabb {
    Aabb::new(t[0], t[0])
        .union(&Aabb::new(t[1], t[1]))
        .union(&Aabb::new(t[2], t[2]))
}

/// Does `shape` centered at `c` overlap the triangle? Touching does not.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn tri_overlaps(shape: CastShape, c: Vec3, t: &[Vec3; 3]) -> bool {
    if !touches(&grown(&shape.bounds(c)), &tri_bounds_of(t)) {
        return false;
    }
    match shape {
        CastShape::Box { half } => Convex::triangle(t, 0.0).overlaps_box(c, half),
        _ => {
            let (r, seg) = shape.round();
            Convex::triangle(t, seg).closest(c).1 < r * r
        }
    }
}

/// [`MeshInstance::shape_cast`]'s brute-force reference: every triangle,
/// in index order.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn shape_cast_mesh_scan(
    shape: CastShape,
    from: Vec3,
    to: Vec3,
    mesh: &MeshInstance,
) -> Option<ShapeHit> {
    let mut best = None;
    for t in 0..mesh.mesh.triangle_count() {
        merge_hit(&mut best, cast_tri(shape, from, to, &mesh.triangle(t), t));
    }
    best
}

/// [`MeshInstance::overlap_shape`]'s brute-force reference.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn overlap_shape_mesh_scan(
    shape: CastShape,
    c: Vec3,
    mesh: &MeshInstance,
    out: &mut [u32],
) -> usize {
    let mut n = 0;
    for t in 0..mesh.mesh.triangle_count() {
        if tri_overlaps(shape, c, &mesh.triangle(t)) {
            if n < out.len() {
                out[n] = t as u32;
            }
            n += 1;
        }
    }
    n
}

/// Is `p` (on the plane of triangle `t`, whose unit normal is `n`) over the
/// triangle, grown by 0.1 mm (so two coplanar triangles that share an edge
/// both own the points on it)?
fn over_triangle(t: &[Vec3; 3], n: Vec3, p: Vec3) -> bool {
    (0..3).all(|i| {
        let (a, b) = (t[i], t[(i + 1) % 3]);
        let e = b - a;
        n.dot(e.cross(p - a)) >= -1e-4 * sqrt(e.dot(e))
    })
}

/// How a triangle's contact ranks: front (the centre in front of its plane,
/// `s >= 0`) before behind, and over the triangle (a face contact) before
/// off it (an edge or corner contact). `2 * edge + behind`.
type ContactClass = usize;

/// One triangle's contact with a shape centred `c` (`None` without an
/// overlap or on a degenerate triangle): the unit direction out, the depth
/// and its [`ContactClass`]. A triangle pushes toward its **front** (its
/// winding's normal `n`), so a body that sank past a one-sided floor comes
/// back up (casts stay two-sided). With `s` the centre's signed distance
/// from the triangle's plane:
/// - round shapes: the centre in front of its closest point `q` on the
///   triangle (extruded by the capsule's half segment) goes away from `q`
///   (`r - |c - q|`); on, inside or behind, along `n` with `r + e - s`,
///   `e = seg·|n.y|` the capsule's reach along `n`;
/// - a box: the smallest overlap over the triangle's axes, and when that
///   points behind the triangle, `n` with `h·|n| - s`.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn tri_penetration(shape: CastShape, c: Vec3, t: &[Vec3; 3]) -> Option<(Vec3, f32, ContactClass)> {
    if !tri_overlaps(shape, c, t) {
        return None;
    }
    let n = unit_normal(t);
    if n == Vec3::ZERO {
        return None;
    }
    let s = (c - t[0]).dot(n);
    let (dir, depth) = match shape {
        CastShape::Box { half } => {
            let (m, d) = Convex::triangle(t, 0.0).push_box(c, half);
            if m.dot(n) < 0.0 {
                (
                    n,
                    half.x * n.x.abs() + half.y * n.y.abs() + half.z * n.z.abs() - s,
                )
            } else {
                (m, d)
            }
        }
        _ => {
            let (r, seg) = shape.round();
            let (q, d2) = Convex::triangle(t, seg).closest(c);
            if d2 > 1e-12 && (c - q).dot(n) >= 0.0 {
                let l = sqrt(d2);
                ((c - q) * (1.0 / l), r - l)
            } else {
                (n, r + seg * n.y.abs() - s)
            }
        }
    };
    let class = 2 * (!over_triangle(t, n, c - n * s)) as usize + (s < 0.0) as usize;
    Some((dir, if depth > 0.0 { depth } else { 0.0 }, class))
}

/// What a mesh query has seen so far, per [`ContactClass`]: the deepest of a
/// front class, the shallowest of a behind one (the lowest triangle on ties:
/// the BVH does not visit in index order).
#[derive(Clone, Copy, Default)]
struct MeshPen {
    best: [Option<Penetration>; 4],
}

impl MeshPen {
    fn keep(&mut self, shape: CastShape, c: Vec3, t: &[Vec3; 3], tri: usize) {
        let Some((normal, depth, class)) = tri_penetration(shape, c, t) else {
            return;
        };
        let p = Penetration {
            index: tri,
            normal,
            depth,
        };
        let front = class & 1 == 0;
        let tie = |b: Penetration| depth == b.depth && tri < b.index;
        if self.best[class].is_none_or(|b| {
            if front {
                depth > b.depth || tie(b)
            } else {
                depth < b.depth || tie(b)
            }
        }) {
            self.best[class] = Some(p);
        }
    }

    /// The first class that has a contact, in the order of the classes: front
    /// face, behind face, front edge, behind edge. Whether it is a front one.
    fn get(&self) -> Option<(Penetration, bool)> {
        (0..4).find_map(|k| self.best[k].map(|p| (p, k & 1 == 0)))
    }
}

/// [`MeshInstance::penetration`]'s brute-force reference: every triangle, in
/// index order.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn penetration_mesh_scan(
    shape: CastShape,
    c: Vec3,
    mesh: &MeshInstance,
) -> Option<Penetration> {
    let mut best = MeshPen::default();
    for t in 0..mesh.mesh.triangle_count() {
        best.keep(shape, c, &mesh.triangle(t), t);
    }
    best.get().map(|(p, _)| p)
}

/// The contact over several meshes as (mesh index, contact): a front
/// contact beats a behind one, the deepest front or the shallowest behind
/// wins, the lowest mesh on ties (the rule of [`MeshInstance::penetration`]
/// across meshes).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn penetration_meshes(
    shape: CastShape,
    c: Vec3,
    meshes: &[&MeshInstance],
) -> Option<(usize, Penetration)> {
    let mut best: Option<(usize, Penetration, bool)> = None;
    for (mi, m) in meshes.iter().enumerate() {
        if let Some((p, front)) = m.penetration_classed(shape, c)
            && best.is_none_or(|(_, b, bf)| {
                (front && !bf)
                    || (front == bf
                        && if front {
                            p.depth > b.depth
                        } else {
                            p.depth < b.depth
                        })
            })
        {
            best = Some((mi, p, front));
        }
    }
    best.map(|(mi, p, _)| (mi, p))
}

/// Keep the `out.len()` lowest values in `out[..kept]` (unordered).
fn insert_lowest_u32(out: &mut [u32], kept: usize, v: u32) -> usize {
    if kept < out.len() {
        out[kept] = v;
        return kept + 1;
    }
    if let Some((at, &max)) = out.iter().enumerate().max_by_key(|&(_, x)| *x)
        && v < max
    {
        out[at] = v;
    }
    kept
}

/// Sweep `shape` against several meshes: the earliest contact as (mesh
/// index, hit), the lowest (mesh, triangle) on ties.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn shape_cast_meshes(
    shape: CastShape,
    from: Vec3,
    to: Vec3,
    meshes: &[&MeshInstance],
) -> Option<(usize, ShapeHit)> {
    let mut best: Option<(usize, ShapeHit)> = None;
    for (mi, m) in meshes.iter().enumerate() {
        if let Some(h) = m.shape_cast(shape, from, to)
            && best.is_none_or(|(_, b)| h.t < b.t)
        {
            best = Some((mi, h));
        }
    }
    best
}

#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn unit_normal(t: &[Vec3; 3]) -> Vec3 {
    let n = (t[1] - t[0]).cross(t[2] - t[0]);
    let l = sqrt(n.dot(n));
    if l < 1e-12 { Vec3::ZERO } else { n * (1.0 / l) }
}

/// Does the XZ rectangle overlap triangle `t`'s XZ shadow (SAT)?
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn rect_tri_xz(min: Vec3, max: Vec3, t: &[Vec3; 3]) -> bool {
    let (tx0, tx1) = (
        t[0].x.min(t[1].x).min(t[2].x),
        t[0].x.max(t[1].x).max(t[2].x),
    );
    let (tz0, tz1) = (
        t[0].z.min(t[1].z).min(t[2].z),
        t[0].z.max(t[1].z).max(t[2].z),
    );
    if tx1 <= min.x || tx0 >= max.x || tz1 <= min.z || tz0 >= max.z {
        return false;
    }
    let corners = [
        (min.x, min.z),
        (max.x, min.z),
        (max.x, max.z),
        (min.x, max.z),
    ];
    for i in 0..3 {
        let (a, b, c) = (t[i], t[(i + 1) % 3], t[(i + 2) % 3]);
        // Edge normal in XZ, oriented away from the third vertex.
        let (nx, nz) = (b.z - a.z, a.x - b.x);
        let side = |x: f32, z: f32| nx * (x - a.x) + nz * (z - a.z);
        let third = side(c.x, c.z);
        if third == 0.0 {
            continue;
        }
        if corners.iter().all(|&(x, z)| side(x, z) * third <= 0.0) {
            return false;
        }
    }
    true
}

/// Akenine-Möller triangle / box overlap (strict enough for walls).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn tri_box(c: Vec3, h: Vec3, t: &[Vec3; 3]) -> bool {
    let v = [t[0] - c, t[1] - c, t[2] - c];
    let e = [v[1] - v[0], v[2] - v[1], v[0] - v[2]];
    let axes_hit = |ax: Vec3| {
        let p = [v[0].dot(ax), v[1].dot(ax), v[2].dot(ax)];
        let r = h.x * ax.x.abs() + h.y * ax.y.abs() + h.z * ax.z.abs();
        let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
        !(lo >= r || hi <= -r)
    };
    let units = [
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
    ];
    for u in units {
        for ed in e {
            let ax = u.cross(ed);
            if ax.dot(ax) > 1e-12 && !axes_hit(ax) {
                return false;
            }
        }
    }
    for u in units {
        if !axes_hit(u) {
            return false;
        }
    }
    let n = e[0].cross(e[1]);
    n.dot(n) <= 1e-12 || axes_hit(n)
}

/// `y`, the height of the plane of `t` at the footprint's uphill corner, or
/// less when that corner is off the triangle (within its XZ bounds, past a
/// diagonal edge): the highest corner of the triangle clipped to the
/// footprint `min..max`. A difference under 1 mm is rounding, and `y` keeps
/// its bits.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(super) fn under_foot<S: Scalar>(y: S, t: [V3<S>; 3], min: V3<S>, max: V3<S>) -> S {
    // A triangle clipped by four sides has at most seven corners. Each side
    // clips one buffer into the other (no copy back: 84 bytes a side were a
    // `memcpy` on the N64).
    let mut first = [t[0]; 7];
    let mut second = [t[0]; 7];
    first[1] = t[1];
    first[2] = t[2];
    let (mut poly, mut next) = (&mut first, &mut second);
    let mut n = 3;
    for side in 0..4 {
        let inside = |p: V3<S>| match side {
            0 => p.x - min.x,
            1 => max.x - p.x,
            2 => p.z - min.z,
            _ => max.z - p.z,
        };
        let mut m = 0;
        for i in 0..n {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            let (da, db) = (inside(a), inside(b));
            // Bounded for data that is not finite.
            if da >= S::ZERO && m < next.len() {
                next[m] = a;
                m += 1;
            }
            if (da >= S::ZERO) != (db >= S::ZERO) && m < next.len() {
                let f = da / (da - db);
                next[m] = V3::new(
                    a.x + (b.x - a.x) * f,
                    a.y + (b.y - a.y) * f,
                    a.z + (b.z - a.z) * f,
                );
                m += 1;
            }
        }
        core::mem::swap(&mut poly, &mut next);
        n = m;
    }
    if n == 0 {
        return y;
    }
    // (A plain value: a float in an `Option` traps on the N64.)
    let mut high = poly[0].y;
    for p in &poly[1..n] {
        if p.y > high {
            high = p.y;
        }
    }
    if high < y - S::from_f32(0.001) {
        high
    } else {
        y
    }
}

impl MeshQuery<f32> for MeshInstance<'_> {
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn support(&self, foot: &Box3<f32>, up_to: f32, min_normal_y: f32) -> Option<MeshSupport<f32>> {
        let column = Aabb::new(
            Vec3::new(foot.min.x, up_to - 1.0e4, foot.min.z),
            Vec3::new(foot.max.x, up_to, foot.max.z),
        );
        let (fmin, fmax) = (Vec3::from(foot.min), Vec3::from(foot.max));
        let mut best: Option<MeshSupport<f32>> = None;
        self.mesh.for_each_tri(&self.local_query(&column), |ti| {
            let t = self.triangle(ti);
            let n = unit_normal(&t);
            if n.y < min_normal_y || n.y <= 0.0 || !rect_tri_xz(fmin, fmax, &t) {
                return true;
            }
            // The plane's highest point over the footprint and the
            // triangle's own XZ bounds (beyond them it is no floor: on
            // cobbles the plane ran 4 cm over what is drawn), within the
            // triangle's height range.
            let x = if n.x < 0.0 {
                fmax.x.min(t[0].x.max(t[1].x).max(t[2].x))
            } else {
                fmin.x.max(t[0].x.min(t[1].x).min(t[2].x))
            };
            let z = if n.z < 0.0 {
                fmax.z.min(t[0].z.max(t[1].z).max(t[2].z))
            } else {
                fmin.z.max(t[0].z.min(t[1].z).min(t[2].z))
            };
            let y = t[0].y - (n.x * (x - t[0].x) + n.z * (z - t[0].z)) / n.y;
            let top = t[0].y.max(t[1].y).max(t[2].y);
            let low = t[0].y.min(t[1].y).min(t[2].y);
            // NaN vertices (damaged data) give NaN bounds: no panic.
            let y = crate::math::clamp_or(y, low, top);
            let y = under_foot(y, t.map(V3::from), foot.min, foot.max);
            if y <= up_to
                && best.is_none_or(|b| y > b.height || (y == b.height && (ti as u32) < b.tri))
            {
                best = Some(MeshSupport {
                    height: y,
                    normal: V3::from(n),
                    tri: ti as u32,
                });
            }
            true
        });
        best
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn blocks(&self, body: &Box3<f32>, min_normal_y: f32) -> bool {
        let q = body.to_aabb();
        let (c, h) = (q.center(), q.half());
        let mut hit = false;
        self.mesh.for_each_tri(&self.local_query(&q), |ti| {
            let t = self.triangle(ti);
            let n = unit_normal(&t);
            if n.y < min_normal_y && tri_box(c, h, &t) {
                hit = true;
                return false;
            }
            true
        });
        hit
    }
}
