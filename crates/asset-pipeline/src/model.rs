//! glTF 2.0 -> TMDL: the 3D model bake, shared by every platform (TMDL is
//! the engine's portable mesh format, parsed no_std by
//! `trino_core::render3d::Mesh`).
//!
//! Real-world low-poly assets (Kenney, Quaternius, ...) are multi-node,
//! multi-primitive and textured, while the engine rasterizes vertex colors
//! only (N64 ceiling). The bake therefore:
//!
//! - walks the default scene and merges **every primitive of every node**,
//!   applying node transforms to positions and normals;
//! - resolves per-vertex colors in priority order: `COLOR_0` when present,
//!   else the material's `baseColorTexture` **sampled at each vertex UV**
//!   (low-poly palette atlases collapse perfectly to flat face colors),
//!   else the material's `baseColorFactor` — always multiplied by the
//!   factor, like glTF specifies;
//! - accepts non-indexed primitives (indices synthesized);
//! - when the file has **animations or a skin**, keeps the node hierarchy as
//!   a skeleton (each vertex follows one joint, the skin's heaviest
//!   influence or the node that owns the mesh; opt-in smooth skinning keeps
//!   two weights, or four on the PC and the Web: a [`SkinBudget`], issue
//!   #178) and samples every
//!   animation into a clip at a fixed rate (`anim_fps`, default 15) —
//!   `trino_core::render3d::Mesh::pose` plays them back on every target;
//! - always appends a bounding sphere covering every animation frame, used
//!   for whole-mesh frustum culling;
//! - with `submeshes = true` (issue #177, ADR 0059) keeps the primitives of
//!   each **material** as an index range instead of merging them: the
//!   `SUBM` section, one range per material, each with its own baked
//!   texture (`textures`), bounds and opacity.
//!
//! `*.prim.ron` sources are procedural placeholder meshes instead
//! ([`crate::primitive`]) — same TMDL output, so swapping a placeholder for
//! the real `.glb` keeps the handle.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use trino_core::render3d::{
    MARKER_NO_JOINT, MAX_JOINTS_WIDE, MAX_MARKER_NAME, MAX_MARKERS, MAX_SKIN_WEIGHTS, MAX_SLOT,
    POSE_JOINTS, TMDL_MAGIC,
};
use trino_core::{AnimRef, ClipId, Mat34, Mesh, Vec3};

/// Column-major glTF node matrix helpers.
fn mat_mul(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for (c, col) in out.iter_mut().enumerate() {
        for (r, cell) in col.iter_mut().enumerate() {
            *cell = (0..4).map(|k| a[k][r] * b[c][k]).sum();
        }
    }
    out
}

fn mat_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for (r, o) in out.iter_mut().enumerate() {
        *o = m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r];
    }
    out
}

fn mat_dir(m: &[[f32; 4]; 4], d: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for (r, o) in out.iter_mut().enumerate() {
        *o = m[0][r] * d[0] + m[1][r] * d[1] + m[2][r] * d[2];
    }
    let len = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2]).sqrt();
    if len > 1e-8 {
        for v in &mut out {
            *v /= len;
        }
    }
    out
}

/// glTF `COLOR_0` is **linear** (the spec; Blender exports it so), while
/// the engine's vertex colors are display (sRGB) bytes like texture texels:
/// convert, rounding to the nearest byte (alpha is linear, no curve).
fn color0_to_display(c: [f32; 4]) -> [u8; 4] {
    let srgb = |l: f32| {
        let l = l.clamp(0.0, 1.0);
        if l <= 0.003_130_8 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        }
    };
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    [
        byte(srgb(c[0])),
        byte(srgb(c[1])),
        byte(srgb(c[2])),
        byte(c[3]),
    ]
}

/// Nearest-neighbor sample of a glTF image at (u, v), repeat wrapping.
fn sample_image(img: &gltf::image::Data, u: f32, v: f32) -> Option<[u8; 4]> {
    let wrap = |t: f32| {
        let f = t - t.floor();
        if f < 0.0 { f + 1.0 } else { f }
    };
    let x = ((wrap(u) * img.width as f32) as u32).min(img.width - 1) as usize;
    let y = ((wrap(v) * img.height as f32) as u32).min(img.height - 1) as usize;
    let at = y * img.width as usize + x;
    use gltf::image::Format;
    Some(match img.format {
        Format::R8 => {
            let g = img.pixels[at];
            [g, g, g, 255]
        }
        Format::R8G8 => {
            let g = img.pixels[at * 2];
            [g, g, g, img.pixels[at * 2 + 1]]
        }
        Format::R8G8B8 => {
            let p = &img.pixels[at * 3..at * 3 + 3];
            [p[0], p[1], p[2], 255]
        }
        Format::R8G8B8A8 => {
            let p = &img.pixels[at * 4..at * 4 + 4];
            [p[0], p[1], p[2], p[3]]
        }
        _ => return None, // 16-bit formats: fall back to the color factor
    })
}

type Mat4 = [[f32; 4]; 4];

const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Inverse of a column-major affine matrix (last row 0,0,0,1).
pub(crate) fn affine_inverse(m: &Mat4) -> Mat4 {
    // a = upper 3x3 (a[r][c] = m[c][r]).
    let a = |r: usize, c: usize| m[c][r];
    let det = a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1))
        - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0));
    let inv_det = if det.abs() > 1e-20 { 1.0 / det } else { 0.0 };
    let mut inv = [[0.0f32; 3]; 3]; // inv[r][c]
    inv[0][0] = (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1)) * inv_det;
    inv[0][1] = (a(0, 2) * a(2, 1) - a(0, 1) * a(2, 2)) * inv_det;
    inv[0][2] = (a(0, 1) * a(1, 2) - a(0, 2) * a(1, 1)) * inv_det;
    inv[1][0] = (a(1, 2) * a(2, 0) - a(1, 0) * a(2, 2)) * inv_det;
    inv[1][1] = (a(0, 0) * a(2, 2) - a(0, 2) * a(2, 0)) * inv_det;
    inv[1][2] = (a(0, 2) * a(1, 0) - a(0, 0) * a(1, 2)) * inv_det;
    inv[2][0] = (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0)) * inv_det;
    inv[2][1] = (a(0, 1) * a(2, 0) - a(0, 0) * a(2, 1)) * inv_det;
    inv[2][2] = (a(0, 0) * a(1, 1) - a(0, 1) * a(1, 0)) * inv_det;
    let t = [m[3][0], m[3][1], m[3][2]];
    let mut out = IDENTITY;
    for r in 0..3 {
        for c in 0..3 {
            out[c][r] = inv[r][c];
        }
        out[3][r] = -(inv[r][0] * t[0] + inv[r][1] * t[1] + inv[r][2] * t[2]);
    }
    out
}

/// Negate without producing `-0.0` (keeps bit-keyed vertex welding canonical).
#[inline]
fn neg(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { -v }
}

/// Translation / rotation (unit quaternion xyzw) / scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
    pub t: [f32; 3],
    pub r: [f32; 4],
    pub s: [f32; 3],
}

impl Trs {
    pub const IDENTITY: Trs = Trs {
        t: [0.0; 3],
        r: [0.0, 0.0, 0.0, 1.0],
        s: [1.0; 3],
    };

    /// Mirror this transform across the YZ plane (`S = diag(-1, 1, 1)`),
    /// yielding `M' = S · M · S`: `t' = (-tx, ty, tz)`, `q' = (x, -y, -z, w)`,
    /// scale unchanged.
    pub fn mirror_x(&mut self) {
        self.t[0] = neg(self.t[0]);
        self.r[1] = neg(self.r[1]);
        self.r[2] = neg(self.r[2]);
    }

    fn matrix(&self) -> Mat4 {
        let [x, y, z, w] = self.r;
        let (xx, yy, zz) = (x * x, y * y, z * z);
        let (xy, xz, yz) = (x * y, x * z, y * z);
        let (wx, wy, wz) = (w * x, w * y, w * z);
        let [sx, sy, sz] = self.s;
        [
            [
                (1.0 - 2.0 * (yy + zz)) * sx,
                2.0 * (xy + wz) * sx,
                2.0 * (xz - wy) * sx,
                0.0,
            ],
            [
                2.0 * (xy - wz) * sy,
                (1.0 - 2.0 * (xx + zz)) * sy,
                2.0 * (yz + wx) * sy,
                0.0,
            ],
            [
                2.0 * (xz + wy) * sz,
                2.0 * (yz - wx) * sz,
                (1.0 - 2.0 * (xx + yy)) * sz,
                0.0,
            ],
            [self.t[0], self.t[1], self.t[2], 1.0],
        ]
    }

    /// Decompose a column-major affine matrix (exact without shear).
    pub(crate) fn from_matrix(m: &Mat4) -> Trs {
        let len = |c: usize| (m[c][0] * m[c][0] + m[c][1] * m[c][1] + m[c][2] * m[c][2]).sqrt();
        let s = [len(0), len(1), len(2)];
        let inv = |v: f32| if v > 1e-12 { 1.0 / v } else { 0.0 };
        // Rotation matrix r[row][col].
        let r = |row: usize, col: usize| m[col][row] * inv(s[col]);
        let trace = r(0, 0) + r(1, 1) + r(2, 2);
        let q = if trace > 0.0 {
            let k = (trace + 1.0).sqrt() * 2.0;
            [
                (r(2, 1) - r(1, 2)) / k,
                (r(0, 2) - r(2, 0)) / k,
                (r(1, 0) - r(0, 1)) / k,
                0.25 * k,
            ]
        } else if r(0, 0) > r(1, 1) && r(0, 0) > r(2, 2) {
            let k = (1.0 + r(0, 0) - r(1, 1) - r(2, 2)).sqrt() * 2.0;
            [
                0.25 * k,
                (r(0, 1) + r(1, 0)) / k,
                (r(0, 2) + r(2, 0)) / k,
                (r(2, 1) - r(1, 2)) / k,
            ]
        } else if r(1, 1) > r(2, 2) {
            let k = (1.0 + r(1, 1) - r(0, 0) - r(2, 2)).sqrt() * 2.0;
            [
                (r(0, 1) + r(1, 0)) / k,
                0.25 * k,
                (r(1, 2) + r(2, 1)) / k,
                (r(0, 2) - r(2, 0)) / k,
            ]
        } else {
            let k = (1.0 + r(2, 2) - r(0, 0) - r(1, 1)).sqrt() * 2.0;
            [
                (r(0, 2) + r(2, 0)) / k,
                (r(1, 2) + r(2, 1)) / k,
                0.25 * k,
                (r(1, 0) - r(0, 1)) / k,
            ]
        };
        Trs {
            t: [m[3][0], m[3][1], m[3][2]],
            r: normalize_quat(q),
            s,
        }
    }
}

fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if len > 1e-12 {
        [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn nlerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let b = if dot < 0.0 {
        [-b[0], -b[1], -b[2], -b[3]]
    } else {
        b
    };
    normalize_quat(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
}

/// The glTF node behind a joint.
#[derive(Clone, Copy, Debug)]
pub struct JointNode {
    /// Index in the file's `nodes`.
    pub node: usize,
    /// The nodes that are no joints between it and the joint above it.
    between: Mat4,
}

impl JointNode {
    /// A joint's local transform (what [`JointData::rest`] and
    /// [`ClipData::frames`] hold) as the node's own.
    pub fn own(&self, local: &Trs) -> Trs {
        Trs::from_matrix(&mat_mul(affine_inverse(&self.between), local.matrix()))
    }
}

/// One joint of a rigid skeleton.
#[derive(Clone, Debug)]
pub struct JointData {
    /// Index of the parent joint (always lower), or -1.
    pub parent: i32,
    /// Maps bind-pose model space into the joint's space.
    pub inverse_bind: [[f32; 4]; 3],
    pub rest: Trs,
}

/// A clip sampled at a fixed rate: `frames[f][joint]` local transforms.
#[derive(Clone, Debug, Default)]
pub struct ClipData {
    pub name: String,
    pub fps: f32,
    pub looping: bool,
    pub frames: Vec<Vec<Trs>>,
    /// Timeline events, sorted: (seconds, name). Baked into `AEVT`.
    pub events: Vec<(f32, String)>,
    /// Root motion the bake took out of the root joint: per frame the
    /// root's ground pose `[x, z, yaw]` from frame 0. Baked into `ROOT`.
    pub root: Option<Vec<[f32; 3]>>,
}

impl ClipData {
    /// Seconds from the first to the last frame (the runtime's
    /// `ClipInfo::duration`).
    pub fn duration(&self) -> f32 {
        if self.frames.len() > 1 && self.fps > 0.0 {
            (self.frames.len() - 1) as f32 / self.fps
        } else {
            0.0
        }
    }
}

#[derive(Clone, Debug)]
pub struct SkeletonData {
    pub joint_of_vertex: Vec<u8>,
    pub joints: Vec<JointData>,
    pub clips: Vec<ClipData>,
}

/// A named empty of the source (`MRKR`, issue #180): a hand socket, a hinge, a
/// pin. Where it sits at the rest pose, in its joint's space.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkerData {
    /// The empty's node name.
    pub name: String,
    /// The joint it follows (`None`: fixed in model space).
    pub joint: Option<u8>,
    /// Row-major 3x4 matrix, in the joint's space (model space without one).
    pub local: [[f32; 4]; 3],
}

/// `M' = S · M · S` for `S = diag(-1, 1, 1)` on a row-major 3x4 matrix.
fn mirror_rows(m: &mut [[f32; 4]; 3]) {
    m[0][1] = neg(m[0][1]);
    m[0][2] = neg(m[0][2]);
    m[0][3] = neg(m[0][3]);
    m[1][0] = neg(m[1][0]);
    m[2][0] = neg(m[2][0]);
}

/// An in-memory mesh about to become a TMDL blob — what both the glTF bake
/// and the procedural primitives produce.
#[derive(Clone, Debug, Default)]
pub struct MeshData {
    /// Write the clips as `ANMC` within these bounds (issue #65); `None`
    /// keeps `ANIM`. A clip that can't compress falls back to `ANIM` whole.
    pub anim_compression: Option<crate::anim_compress::Bounds>,
    /// The skeleton's joint names (glTF node names; tools and `ik`).
    pub joint_names: Vec<String>,
    /// Each joint's node in the glTF, for a tool that writes a clip back
    /// (`anim fit`). Not baked.
    pub joint_nodes: Vec<JointNode>,
    /// Foot IK chains (`IKCH`): the pelvis joint (or none) and up to two
    /// legs of `[hip, knee, foot]` joints.
    pub ik: Option<(Option<u8>, Vec<[u8; 3]>)>,
    /// Helper joint rules (`HLPR`, issue #396): twist and bend correctives
    /// evaluated after clips, layers and foot IK.
    pub helpers: Vec<HelperRuleData>,
    /// Spring chains and their colliders (`SPRG`, issue #399).
    pub springs: Option<crate::springs::SpringData>,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub skeleton: Option<SkeletonData>,
    /// Texture coordinates (one per vertex) — written as `TXUV` only when
    /// the model is textured (`texture` set).
    pub uvs: Vec<[f32; 2]>,
    /// Default texture (sprite handle) -> `TXID`; UVs are kept iff set.
    pub texture: Option<u32>,
    /// Smooth skinning: (second joint, weight 0..255) per vertex -> `SKW2`
    /// (written only when some vertex actually blends).
    pub blend: Vec<[u8; 2]>,
    /// Four-weight smooth skinning (issue #178): per vertex the three extra
    /// joints and their weight bytes `[j1, j2, j3, w1, w2, w3]` -> `SKW4`
    /// (written only when some vertex has a weight; replaces `blend`). The
    /// first joint is the skeleton's `joint_of_vertex`, with the weight
    /// the other three leave of 255.
    pub wide: Vec<[u8; 6]>,
    /// What the skeleton may hold (`None`: the engine's own ceiling,
    /// [`MAX_JOINTS_WIDE`]).
    pub budget: Option<SkinBudget>,
    /// Color slot per vertex (0..=4, glTF `_SLOT`) -> `SLOT` (written only
    /// when some vertex has a non-zero slot). Empty = no slots.
    pub slots: Vec<u8>,
    /// Leaf flutter mask per vertex (0..=254, glTF `_FLUTTER`) -> `FLUT`
    /// (issue #374). Empty = no mask: the wind goes by height.
    pub flutter: Vec<u8>,
    /// The index array split by material (`SUBM`, issue #177): ascending,
    /// disjoint, covering `indices`. Written only with two or more, so a
    /// model without them encodes as it always did. Empty = one submesh.
    pub submeshes: Vec<SubmeshData>,
    /// The source's named empties -> `MRKR` (written only when there are
    /// any).
    pub markers: Vec<MarkerData>,
    /// Write the UVs of a model without a texture: its maps are read by them.
    pub keep_uvs: bool,
    /// Bake a box per joint (`JBND`, the manifest's `joint_bounds`): the
    /// vertices each joint owns, in its own space at the bind pose.
    pub joint_bounds: bool,
    /// Per-vertex toon attributes (`[ramp_bias, line_width]`, glTF `_RAMP` /
    /// `_LINE`) -> `TOON` (PC and Web only; written when any vertex differs
    /// from `[128, 255]` or `toon_normals` is non-empty).
    pub toon_attrs: Vec<[u8; 2]>,
    /// Per-vertex welded smooth normals (`[nx, ny, nz]` snorm `i8`) -> `TOON`
    /// with `TOON_FLAG_NORMALS` (PC and Web only, opt-in `outline_normals`).
    pub toon_normals: Vec<[i8; 3]>,
    /// What a generated level of detail may take away at each vertex (glTF
    /// `_LOD`, issue #376): 0 as the rest, up to 1 protected (1: it stays),
    /// less than 0 first of all. Empty = no attribute. The bake's alone,
    /// never in the TMDL.
    pub lod_priority: Vec<f32>,
    /// Surface values per vertex of a model with a palette (`[entry, dirt,
    /// occlusion, free]`, issue #367) -> `SURF` (PC and Web only). Empty
    /// without one.
    pub surf: Vec<[u8; 4]>,
    /// Where `surf` was read from (`model inspect`).
    pub surf_facts: SurfFacts,
    /// The id of the palette `surf` indexes (0: none).
    pub surf_palette: u32,
    /// What of a material's parallax depth the march draws at each vertex
    /// (`relief_edges` on the PC and the Web, issue #368): 255 all of it, 0
    /// none, where the strip's triangles are the relief -> `RLFW`. Empty =
    /// all of it everywhere.
    pub relief: Vec<u8>,
    /// A second texture coordinate per vertex -> `UV2 `: of a decal over a
    /// marched surface, that surface's (ADR 0129 §8). Empty = none.
    pub uv2: Vec<[f32; 2]>,
}

/// Where a palette model's surface values came from, in vertices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfFacts {
    /// `_ENTRY` (and `_DIRT`, `_OCCL`, `_WET`) or `_SURF`.
    pub attributes: usize,
    /// `COLOR_1` (`surf = "color1"`).
    pub color1: usize,
    /// Nothing: entry 0, no dirt, no occlusion.
    pub none: usize,
    /// `COLOR_1` green values between two entries; the fraction is dropped.
    pub fractions: usize,
    /// `_ENTRY` or `_SURF` entries that are not whole numbers: the bake
    /// refuses them.
    pub between: usize,
}

/// The first section of a TMDL that is not one of `kept`, or `None` when all
/// are, or the header is short. [`MeshData::from_tmdl`] drops what it does not
/// read, so whoever writes a mesh again from it says here what it may drop.
pub fn lost_section(tmdl: &[u8], kept: &[&[u8]]) -> Option<[u8; 4]> {
    let word = |at: usize| {
        let b = tmdl.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(u32::from_le_bytes(b) as usize)
    };
    // Positions, normals and colors, then the indices.
    let (v, i) = (word(4)?, word(8)?);
    let mut at = v
        .checked_mul(28)?
        .checked_add(i.checked_mul(2)?)?
        .checked_add(12)?;
    while let (Some(tag), Some(len)) = (tmdl.get(at..at.checked_add(4)?), word(at + 4)) {
        let tag: [u8; 4] = tag.try_into().ok()?;
        if !kept.contains(&tag.as_slice()) {
            return Some(tag);
        }
        at = at.checked_add(8)?.checked_add(len)?;
    }
    None
}

/// One submesh of a [`MeshData`]: the triangles of one material.
#[derive(Clone, Debug, PartialEq)]
pub struct SubmeshData {
    /// First index and index count in [`MeshData::indices`] (multiples of 3).
    pub first_index: u32,
    pub index_count: u32,
    /// Its baked texture (a sprite handle); `None` inherits the model's.
    pub texture: Option<u32>,
    /// The glTF material index, [`trino_core::render3d::NO_MATERIAL`] for
    /// the default material.
    pub material: u32,
    /// The glTF material's name, for messages (not baked).
    pub name: Option<String>,
}

fn section(blob: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    blob.extend_from_slice(tag);
    blob.extend_from_slice(&(body.len() as u32).to_le_bytes());
    blob.extend_from_slice(body);
}

fn put_f32s(out: &mut Vec<u8>, vals: &[f32]) {
    for v in vals {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn put_trs(out: &mut Vec<u8>, trs: &Trs) {
    put_f32s(out, &trs.t);
    put_f32s(out, &trs.r);
    put_f32s(out, &trs.s);
}

impl MeshData {
    /// Mirror geometry, skeleton and clips across the YZ plane
    /// (`S = diag(-1, 1, 1)`, issue #171) so a right-handed glTF draws as
    /// authored in Trino's left-handed world (+X right, +Y up, +Z forward):
    ///
    /// - positions and normals negate X (`v' = S·v`, `n' = S·n`);
    /// - each triangle swaps its second and third indices so geometric face
    ///   normals and front-face culling match the mirrored normals;
    /// - joint inverse-bind matrices conjugate by `S` (`M' = S·M·S`);
    /// - joint rest and clip TRS mirror translation (`-tx`) and quaternion
    ///   (`(x, -y, -z, w)`), leaving scale unchanged.
    pub fn mirror_x(&mut self) {
        for p in &mut self.positions {
            p[0] = neg(p[0]);
        }
        for n in &mut self.normals {
            n[0] = neg(n[0]);
        }
        for n in &mut self.toon_normals {
            n[0] = n[0].saturating_neg();
        }
        for tri in self.indices.as_chunks_mut::<3>().0 {
            tri.swap(1, 2);
        }
        for m in &mut self.markers {
            mirror_rows(&mut m.local);
        }
        for h in &mut self.helpers {
            if let HelperRuleData::Bend { at, .. } = h {
                for (_, off) in at {
                    off[0] = neg(off[0]);
                }
            }
        }
        if let Some(s) = &mut self.springs {
            s.mirror_x();
        }
        if let Some(skel) = &mut self.skeleton {
            for j in &mut skel.joints {
                // M' = S * M * S for S = diag(-1, 1, 1, 1) negates row 0's
                // columns 1..=3 and column 0's rows 1..=2.
                j.inverse_bind[0][1] = neg(j.inverse_bind[0][1]);
                j.inverse_bind[0][2] = neg(j.inverse_bind[0][2]);
                j.inverse_bind[0][3] = neg(j.inverse_bind[0][3]);
                j.inverse_bind[1][0] = neg(j.inverse_bind[1][0]);
                j.inverse_bind[2][0] = neg(j.inverse_bind[2][0]);
                j.rest.mirror_x();
            }
            for clip in &mut skel.clips {
                for frame in &mut clip.frames {
                    for trs in frame {
                        trs.mirror_x();
                    }
                }
                if let Some(root) = &mut clip.root {
                    for f in root {
                        f[0] = neg(f[0]);
                        f[2] = neg(f[2]);
                    }
                }
            }
        }
    }

    /// Reorder for the engine's per-draw vertex cache (`trino_core::
    /// render3d`, 32 direct-mapped slots keyed by `index % 32`): triangles
    /// sorted (stably) by their lowest vertex, then vertices renumbered in
    /// first-use order, so a vertex's reuses come while it is still cached.
    /// Exporters do not order for this — Blender's glTF output missed on
    /// every reference (boar: 210 transforms for 140 vertices), and on the
    /// N64 each transform costs ~17 us. Pixels are unchanged (same triangles,
    /// same winding); already-local meshes (quads written as 4 consecutive
    /// vertices) come out identical.
    pub fn optimize_vertex_order(&mut self) {
        let n = self.positions.len();
        let mut tris: Vec<[u32; 3]> = self.indices.as_chunks::<3>().0.to_vec();
        // Each submesh keeps its own triangles (its range of the index
        // array); without submeshes, one range: the whole array.
        let whole = [(0, tris.len())];
        let ranges: Vec<(usize, usize)> = if self.submeshes.is_empty() {
            whole.to_vec()
        } else {
            self.submeshes
                .iter()
                .map(|r| {
                    let a = r.first_index as usize / 3;
                    (a, a + r.index_count as usize / 3)
                })
                .collect()
        };
        for (a, b) in ranges {
            tris[a..b].sort_by_key(|t| t[0].min(t[1]).min(t[2]));
        }
        let mut remap = vec![u32::MAX; n];
        let mut order = Vec::with_capacity(n);
        for i in tris.iter().flatten() {
            if remap[*i as usize] == u32::MAX {
                remap[*i as usize] = order.len() as u32;
                order.push(*i as usize);
            }
        }
        // Unreferenced vertices keep their relative order at the end.
        for (i, r) in remap.iter_mut().enumerate() {
            if *r == u32::MAX {
                *r = order.len() as u32;
                order.push(i);
            }
        }
        self.indices = tris.iter().flatten().map(|i| remap[*i as usize]).collect();
        fn permute<T: Copy>(v: &mut Vec<T>, order: &[usize]) {
            if v.len() == order.len() {
                *v = order.iter().map(|&i| v[i]).collect();
            }
        }
        permute(&mut self.positions, &order);
        permute(&mut self.normals, &order);
        permute(&mut self.colors, &order);
        permute(&mut self.uvs, &order);
        permute(&mut self.blend, &order);
        permute(&mut self.wide, &order);
        permute(&mut self.slots, &order);
        permute(&mut self.flutter, &order);
        permute(&mut self.toon_attrs, &order);
        permute(&mut self.toon_normals, &order);
        permute(&mut self.surf, &order);
        permute(&mut self.lod_priority, &order);
        permute(&mut self.relief, &order);
        permute(&mut self.uv2, &order);
        if let Some(skel) = &mut self.skeleton {
            permute(&mut skel.joint_of_vertex, &order);
        }
    }

    /// Angle-weighted geometric face normals averaged over coincident vertex
    /// positions (welded at 0.1 mm): smooth across hard edges and UV seams,
    /// invariant to quad triangulation diagonals, and independent of
    /// artist-edited shading normals (issue #400, ADR 0115).
    pub fn welded_smooth_normals(&self) -> Vec<trino_core::Vec3> {
        use std::collections::HashMap;
        use trino_core::Vec3;
        let key = |p: [f32; 3]| -> [i64; 3] {
            [
                (p[0] as f64 * 10_000.0).round() as i64,
                (p[1] as f64 * 10_000.0).round() as i64,
                (p[2] as f64 * 10_000.0).round() as i64,
            ]
        };
        let mut accum: HashMap<[i64; 3], Vec3> = HashMap::with_capacity(self.positions.len());
        for tri in self.indices.as_chunks::<3>().0 {
            let pts = tri.map(|i| {
                let p = self.positions[i as usize];
                Vec3::new(p[0], p[1], p[2])
            });
            let fnrm = (pts[1] - pts[0]).cross(pts[2] - pts[0]);
            let flen2 = fnrm.dot(fnrm);
            if flen2 <= 1e-12 {
                continue;
            }
            let unit = fnrm * (1.0 / flen2.sqrt());
            for corner in 0..3 {
                let e1 = pts[(corner + 1) % 3] - pts[corner];
                let e2 = pts[(corner + 2) % 3] - pts[corner];
                let d1 = e1.dot(e1).sqrt();
                let d2 = e2.dot(e2).sqrt();
                if d1 <= 1e-8 || d2 <= 1e-8 {
                    continue;
                }
                let cos_a = (e1.dot(e2) / (d1 * d2)).clamp(-1.0, 1.0);
                let angle = cos_a.acos();
                let k = key(self.positions[tri[corner] as usize]);
                let entry = accum.entry(k).or_insert(Vec3::ZERO);
                *entry += unit * angle;
            }
        }
        self.positions
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let sum = accum.get(&key(p)).copied().unwrap_or(Vec3::ZERO);
                let len2 = sum.dot(sum);
                if len2 > 1e-12 {
                    sum * (1.0 / len2.sqrt())
                } else {
                    let n = self.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
                    let v = Vec3::new(n[0], n[1], n[2]);
                    let l2 = v.dot(v);
                    if l2 > 1e-12 {
                        v * (1.0 / l2.sqrt())
                    } else {
                        Vec3::new(0.0, 1.0, 0.0)
                    }
                }
            })
            .collect()
    }

    /// Populate [`Self::toon_normals`] with welded smooth normals encoded as
    /// snorm `[i8; 3]` for TMDL `TOON` (`TOON_FLAG_NORMALS`, PC/Web only).
    pub fn compute_outline_normals(&mut self) {
        self.toon_normals = self
            .welded_smooth_normals()
            .into_iter()
            .map(trino_core::toon::encode_smooth_normal)
            .collect();
    }

    /// Append a static inverted-hull outline shell as ordinary triangles
    /// (console tier for `outline_hull`, issue #400, ADR 0115): vertices are
    /// pushed outward along welded smooth normals by `width_cm * 0.01`
    /// (modulated by `_LINE` if present), colored solid `hull.color`, keeping
    /// rigid/smooth joint bindings, with reversed triangle winding so back
    /// faces draw the outline.
    pub fn append_outline_hull(&mut self, hull: OutlineHullDecl) -> Result<(), String> {
        if !(hull.width_cm > 0.0 && hull.width_cm.is_finite()) || self.positions.is_empty() {
            return Ok(());
        }
        let base_v = self.positions.len();
        if base_v * 2 > u16::MAX as usize {
            return Err(format!(
                "outline_hull would double {base_v} vertices past the 65535 TMDL index limit"
            ));
        }
        let smooth = self.welded_smooth_normals();
        let width_m = hull.width_cm * 0.01;
        let line_scales: Vec<f32> = (0..base_v)
            .map(|i| self.toon_attrs.get(i).map_or(1.0, |a| a[1] as f32 / 255.0))
            .collect();
        let has_uvs = self.uvs.len() == base_v;
        let has_blend = self.blend.len() == base_v;
        let has_wide = self.wide.len() == base_v;
        let has_slots = self.slots.len() == base_v;
        let has_toon_attrs = self.toon_attrs.len() == base_v;
        let has_toon_normals = self.toon_normals.len() == base_v;

        self.positions.reserve(base_v);
        self.normals.reserve(base_v);
        self.colors.reserve(base_v);
        for i in 0..base_v {
            let p = self.positions[i];
            let n = smooth[i];
            let push = width_m * line_scales[i];
            self.positions
                .push([p[0] + n.x * push, p[1] + n.y * push, p[2] + n.z * push]);
            self.normals.push([n.x, n.y, n.z]);
            self.colors
                .push([hull.color[0], hull.color[1], hull.color[2], 255]);
        }
        if has_uvs {
            self.uvs.reserve(base_v);
            for i in 0..base_v {
                self.uvs.push(self.uvs[i]);
            }
        }
        if has_blend {
            self.blend.reserve(base_v);
            for i in 0..base_v {
                self.blend.push(self.blend[i]);
            }
        }
        if has_wide {
            self.wide.reserve(base_v);
            for i in 0..base_v {
                self.wide.push(self.wide[i]);
            }
        }
        if has_slots {
            self.slots.reserve(base_v);
            for _ in 0..base_v {
                self.slots.push(0);
            }
        }
        if self.flutter.len() == base_v {
            self.flutter.extend_from_within(..);
        }
        if has_toon_attrs {
            self.toon_attrs.reserve(base_v);
            for i in 0..base_v {
                self.toon_attrs.push(self.toon_attrs[i]);
            }
        }
        if self.relief.len() == base_v {
            self.relief.extend_from_within(..);
        }
        if self.uv2.len() == base_v {
            self.uv2.extend_from_within(..);
        }
        if has_toon_normals {
            self.toon_normals.reserve(base_v);
            for i in 0..base_v {
                self.toon_normals.push(self.toon_normals[i]);
            }
        }
        if self.surf.len() == base_v {
            self.surf.extend_from_within(..);
        }
        if let Some(skel) = &mut self.skeleton {
            skel.joint_of_vertex.reserve(base_v);
            for i in 0..base_v {
                skel.joint_of_vertex.push(skel.joint_of_vertex[i]);
            }
        }

        let base_idx = self.indices.len();
        let off = base_v as u32;
        let src_tris: Vec<[u32; 3]> = self.indices.as_chunks::<3>().0.to_vec();
        for [a, b, c] in src_tris {
            // Skip triangles where every corner has zero `_LINE` width.
            if line_scales[a as usize] == 0.0
                && line_scales[b as usize] == 0.0
                && line_scales[c as usize] == 0.0
            {
                continue;
            }
            // Inverted winding so back faces draw the outline.
            self.indices.extend_from_slice(&[a + off, c + off, b + off]);
        }
        let added = self.indices.len() - base_idx;
        if added > 0 && !self.submeshes.is_empty() && self.submeshes.len() < 8 {
            self.submeshes.push(SubmeshData {
                first_index: base_idx as u32,
                index_count: added as u32,
                texture: None,
                material: trino_core::render3d::NO_MATERIAL,
                name: None,
            });
        }
        Ok(())
    }

    /// The `MRKR` body: the markers, checked against the format's limits.
    fn encode_markers(&self) -> Result<Vec<u8>, String> {
        if self.markers.len() > MAX_MARKERS {
            return Err(format!(
                "{} markers exceed the engine limit of {MAX_MARKERS} — drop the empties the game \
                 never asks for",
                self.markers.len()
            ));
        }
        let joints = self.skeleton.as_ref().map_or(0, |s| s.joints.len());
        let mut body = (self.markers.len() as u32).to_le_bytes().to_vec();
        let mut seen = std::collections::HashSet::new();
        for m in &self.markers {
            if m.name.len() > MAX_MARKER_NAME {
                return Err(format!(
                    "marker `{}` has a name of {} bytes (at most {MAX_MARKER_NAME})",
                    m.name,
                    m.name.len()
                ));
            }
            if !seen.insert(m.name.as_str()) {
                return Err(format!(
                    "two markers are called `{}` — rename one of the empties",
                    m.name
                ));
            }
            if let Some(j) = m.joint
                && (j as usize >= joints || j == MARKER_NO_JOINT)
            {
                return Err(format!(
                    "marker `{}` follows joint {j} of a skeleton of {joints}",
                    m.name
                ));
            }
            body.push(m.joint.unwrap_or(MARKER_NO_JOINT));
            body.push(m.name.len() as u8);
            body.extend_from_slice(m.name.as_bytes());
            for row in &m.local {
                put_f32s(&mut body, row);
            }
        }
        Ok(body)
    }

    /// The `JBND` body: per joint that owns vertices, the box of them in the
    /// joint's own space at the bind pose (inverse bind times position).
    fn encode_joint_bounds(&self) -> Result<Vec<u8>, String> {
        let Some(skel) = &self.skeleton else {
            return Err("joint_bounds needs a skeleton (the model has none)".into());
        };
        let mut boxes: Vec<Option<([f32; 3], [f32; 3])>> = vec![None; skel.joints.len()];
        for (p, &j) in self.positions.iter().zip(&skel.joint_of_vertex) {
            let Some(joint) = skel.joints.get(j as usize) else {
                continue;
            };
            let ibm = &joint.inverse_bind;
            let q: [f32; 3] = std::array::from_fn(|r| {
                ibm[r][0] * p[0] + ibm[r][1] * p[1] + ibm[r][2] * p[2] + ibm[r][3]
            });
            let b = boxes[j as usize].get_or_insert((q, q));
            for k in 0..3 {
                b.0[k] = b.0[k].min(q[k]);
                b.1[k] = b.1[k].max(q[k]);
            }
        }
        let owned = boxes.iter().flatten().count();
        let mut body = (owned as u32).to_le_bytes().to_vec();
        for (j, (lo, hi)) in boxes
            .iter()
            .enumerate()
            .filter_map(|(j, b)| Some((j, (*b)?)))
        {
            body.push(j as u8);
            put_f32s(&mut body, &lo);
            put_f32s(&mut body, &hi);
        }
        Ok(body)
    }

    /// The `HLPR` body: helper joint rules checked against the format's limits.
    fn encode_helpers(&self, joints: usize) -> Result<Vec<u8>, String> {
        use trino_core::anim::helpers::{
            BEND_FLAG_SCALE, KIND_BEND, KIND_TWIST, MAX_BEND_KEYS, MAX_HELPERS,
        };
        if self.helpers.len() > MAX_HELPERS {
            return Err(format!(
                "{} helper rules exceed the engine limit of {MAX_HELPERS}",
                self.helpers.len()
            ));
        }
        let mut body = (self.helpers.len() as u32).to_le_bytes().to_vec();
        for rule in &self.helpers {
            match rule {
                HelperRuleData::Twist {
                    target,
                    from,
                    axis,
                    share,
                } => {
                    body.push(KIND_TWIST);
                    body.push(*target);
                    body.push(*from);
                    body.push(*axis as u8);
                    put_f32s(&mut body, &[*share]);
                }
                HelperRuleData::Bend {
                    target,
                    from,
                    at,
                    scale,
                } => {
                    if at.is_empty() || at.len() > MAX_BEND_KEYS {
                        return Err(format!(
                            "bend helper has {} angle keys (expected 1..={MAX_BEND_KEYS})",
                            at.len()
                        ));
                    }
                    if scale.len() > MAX_BEND_KEYS {
                        return Err(format!(
                            "bend helper has {} scale keys (expected 0..={MAX_BEND_KEYS})",
                            scale.len()
                        ));
                    }
                    let flags = if scale.is_empty() { 0 } else { BEND_FLAG_SCALE };
                    body.push(KIND_BEND);
                    body.push(*target);
                    body.push(*from);
                    body.push(flags);
                    body.push(at.len() as u8);
                    body.push(scale.len() as u8);
                    for (ang, off) in at {
                        put_f32s(&mut body, &[*ang, off[0], off[1], off[2]]);
                    }
                    for (ang, sc) in scale {
                        put_f32s(&mut body, &[*ang, sc[0], sc[1], sc[2]]);
                    }
                }
            }
        }
        if !trino_core::anim::helpers::check(&body, joints) {
            return Err(
                "helpers: invalid rule (out-of-range joint, self-driving, chained helper, \
                 unsorted angles, or non-finite value)"
                    .into(),
            );
        }
        Ok(body)
    }

    /// The static geometry of a baked TMDL, as the scene products read it
    /// (ADR 0129): positions, normals, colors, UVs, indices, the default
    /// texture, the submeshes, the color slots, the march's weights and a
    /// palette model's surfaces. Skeleton, clips and the other sections are
    /// left behind (no stage reads a mesh that moves).
    pub fn from_tmdl(bytes: &[u8]) -> Result<MeshData, String> {
        let mesh = Mesh::from_tmdl(bytes).map_err(|e| format!("TMDL: {e:?}"))?;
        let n = mesh.vertex_count;
        let three = |v: Vec3| [v.x, v.y, v.z];
        let mut out = MeshData {
            uv2: ((0..n).filter_map(|i| mesh.uv2(i)))
                .map(|uv| [uv.x, uv.y])
                .collect(),
            positions: (0..n).map(|i| three(mesh.position(i))).collect(),
            normals: (0..n).map(|i| three(mesh.normal(i))).collect(),
            colors: (0..n)
                .map(|i| {
                    let c = mesh.color(i);
                    [c.r, c.g, c.b, c.a]
                })
                .collect(),
            indices: (0..mesh.index_count)
                .map(|i| mesh.index(i) as u32)
                .collect(),
            texture: mesh.default_texture().map(|t| t.0),
            ..MeshData::default()
        };
        if mesh.has_uvs() {
            out.uvs = (0..n)
                .map(|i| {
                    let uv = mesh.uv(i);
                    [uv.x, uv.y]
                })
                .collect();
        }
        if mesh.slots_used() != 0 {
            out.slots = (0..n).map(|i| mesh.slot(i)).collect();
        }
        // (A copy made from this mesh has its triangles, strip and all.)
        if mesh.has_march_weights() {
            out.relief = (0..n).map(|i| mesh.march_weight(i)).collect();
        }
        out.flutter = (0..n).filter_map(|i| mesh.flutter(i)).collect();
        // A palette model's surfaces (PC and Web): a copy of it (a burned
        // receiver) still draws its palette.
        if let Some(palette) = mesh.surf_palette() {
            out.surf = (0..n).filter_map(|i| mesh.surf(i)).collect();
            out.surf_palette = palette.0;
        }
        out.submeshes = (0..mesh.submesh_count())
            .filter_map(|i| mesh.submesh(i))
            .map(|s| SubmeshData {
                first_index: s.first_index,
                index_count: s.index_count,
                texture: s.texture.map(|t| t.0),
                material: s.material,
                name: None,
            })
            .collect();
        Ok(out)
    }

    /// Serialize to TMDL (base arrays + `SKEL`/`ANIM` + `BNDS`).
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        if self.positions.is_empty() {
            return Err("mesh has no triangle geometry".into());
        }
        if self.positions.len() > u16::MAX as usize {
            return Err(format!(
                "{} vertices exceed the engine's u16 index space (split the model or decimate it)",
                self.positions.len()
            ));
        }
        let mut blob = Vec::new();
        blob.extend_from_slice(TMDL_MAGIC);
        blob.extend_from_slice(&(self.positions.len() as u32).to_le_bytes());
        blob.extend_from_slice(&(self.indices.len() as u32).to_le_bytes());
        for p in &self.positions {
            put_f32s(&mut blob, p);
        }
        for n in &self.normals {
            put_f32s(&mut blob, n);
        }
        for c in &self.colors {
            blob.extend_from_slice(c);
        }
        for i in &self.indices {
            blob.extend_from_slice(&(*i as u16).to_le_bytes());
        }

        if let Some(skel) = &self.skeleton {
            let budget = self.budget.as_ref().unwrap_or(&SkinBudget::WIDE);
            if let Some(why) = budget.check_joints(skel.joints.len()) {
                return Err(why);
            }
            let mut body = Vec::new();
            body.extend_from_slice(&(skel.joints.len() as u32).to_le_bytes());
            body.extend_from_slice(&skel.joint_of_vertex);
            for j in &skel.joints {
                body.extend_from_slice(&j.parent.to_le_bytes());
                for row in &j.inverse_bind {
                    put_f32s(&mut body, row);
                }
                put_trs(&mut body, &j.rest);
            }
            section(&mut blob, b"SKEL", &body);
            if let Some((pelvis, legs)) = &self.ik {
                let mut body = vec![legs.len() as u8, pelvis.unwrap_or(0xFF)];
                for l in legs {
                    body.extend_from_slice(l);
                }
                section(&mut blob, b"IKCH", &body);
            }
            if !self.helpers.is_empty() {
                let body = self.encode_helpers(skel.joints.len())?;
                section(&mut blob, b"HLPR", &body);
            }
            if let Some(springs) = &self.springs {
                section(&mut blob, b"SPRG", &springs.encode(skel)?);
            }
            if self.wide.iter().any(|r| r[3..].iter().any(|&w| w != 0)) {
                if self.wide.len() != self.positions.len() {
                    return Err("smooth skin: one four-weight record per vertex expected".into());
                }
                if self
                    .budget
                    .as_ref()
                    .is_some_and(|b| b.max_weights < MAX_SKIN_WEIGHTS)
                {
                    return Err("four-weight skinning is for the PC and the Web".into());
                }
                let body: Vec<u8> = self.wide.iter().flatten().copied().collect();
                section(&mut blob, b"SKW4", &body);
            } else if self.blend.iter().any(|b| b[1] != 0) {
                if self.blend.len() != self.positions.len() {
                    return Err("smooth skin: one blend pair per vertex expected".into());
                }
                let body: Vec<u8> = self.blend.iter().flatten().copied().collect();
                section(&mut blob, b"SKW2", &body);
            }
            let compressed = match (&self.anim_compression, skel.clips.is_empty()) {
                (Some(b), false) => crate::anim_compress::encode(skel, b)
                    .ok()
                    .filter(|(body, _)| {
                        // Only when it saves RAM.
                        let raw: usize = skel
                            .clips
                            .iter()
                            .map(|c| 16 + c.frames.len() * skel.joints.len() * 40)
                            .sum();
                        body.len() < raw + 4
                    })
                    .map(|(body, _)| body),
                _ => None,
            };
            if let Some(body) = compressed {
                section(&mut blob, b"ANMC", &body);
            } else if !skel.clips.is_empty() {
                let mut body = Vec::new();
                body.extend_from_slice(&(skel.clips.len() as u32).to_le_bytes());
                for c in &skel.clips {
                    body.extend_from_slice(&ClipId::from_name(&c.name).0.to_le_bytes());
                    put_f32s(&mut body, &[c.fps]);
                    body.extend_from_slice(&(c.frames.len() as u32).to_le_bytes());
                    body.extend_from_slice(&(c.looping as u32).to_le_bytes());
                    for frame in &c.frames {
                        for trs in frame {
                            put_trs(&mut body, trs);
                        }
                    }
                }
                section(&mut blob, b"ANIM", &body);
            }
            let roots: Vec<&ClipData> = skel.clips.iter().filter(|c| c.root.is_some()).collect();
            if !roots.is_empty() {
                let mut body = (roots.len() as u32).to_le_bytes().to_vec();
                for c in roots {
                    let track = c.root.as_ref().unwrap();
                    body.extend_from_slice(&ClipId::from_name(&c.name).0.to_le_bytes());
                    put_f32s(&mut body, &[c.fps]);
                    body.extend_from_slice(&(track.len() as u32).to_le_bytes());
                    for f in track {
                        put_f32s(&mut body, f);
                    }
                }
                section(&mut blob, b"ROOT", &body);
            }
            let evented: Vec<&ClipData> =
                skel.clips.iter().filter(|c| !c.events.is_empty()).collect();
            if !evented.is_empty() {
                let mut body = (evented.len() as u32).to_le_bytes().to_vec();
                for c in evented {
                    body.extend_from_slice(&ClipId::from_name(&c.name).0.to_le_bytes());
                    body.extend_from_slice(&(c.events.len() as u32).to_le_bytes());
                    for (t, name) in &c.events {
                        put_f32s(&mut body, &[*t]);
                        body.extend_from_slice(
                            &trino_core::anim::EventId::from_name(name).0.to_le_bytes(),
                        );
                        body.extend_from_slice(&event_sound(name).to_le_bytes());
                    }
                }
                section(&mut blob, b"AEVT", &body);
            }
        }

        // Submeshes (`SUBM`): only two or more are a split; each one's
        // texture needs the UVs as the model's does.
        let split = self.submeshes.len() >= 2;
        if split {
            self.check_submeshes()?;
        }
        let ranged_texture = split && self.submeshes.iter().any(|r| r.texture.is_some());
        if self.texture.is_some() || ranged_texture || self.keep_uvs || !self.surf.is_empty() {
            if self.uvs.len() != self.positions.len() {
                return Err(format!(
                    "textured model has {} UVs for {} vertices (export TEXCOORD_0)",
                    self.uvs.len(),
                    self.positions.len()
                ));
            }
            let mut body = Vec::with_capacity(self.uvs.len() * 8);
            for uv in &self.uvs {
                put_f32s(&mut body, uv);
            }
            section(&mut blob, b"TXUV", &body);
            if let Some(tex) = self.texture {
                section(&mut blob, b"TXID", &tex.to_le_bytes());
            }
        }

        if self.slots.iter().any(|&s| s != 0) {
            if self.slots.len() != self.positions.len() {
                return Err(format!(
                    "{} color slots for {} vertices (one `_SLOT` per vertex expected)",
                    self.slots.len(),
                    self.positions.len()
                ));
            }
            if let Some(s) = self.slots.iter().find(|&&s| s > MAX_SLOT) {
                return Err(format!("color slot {s} is out of range 0..={MAX_SLOT}"));
            }
            section(&mut blob, b"SLOT", &self.slots);
        }
        if !self.relief.is_empty() {
            let v = self.positions.len();
            if self.relief.len() != v {
                return Err(format!(
                    "{} relief weights for {v} vertices",
                    self.relief.len()
                ));
            }
            section(&mut blob, b"RLFW", &self.relief);
        }

        if !self.uv2.is_empty() {
            let v = self.positions.len();
            if self.uv2.len() != v {
                return Err(format!(
                    "{} second coordinates for {v} vertices",
                    self.uv2.len()
                ));
            }
            let mut body = Vec::with_capacity(v * 8);
            for uv in &self.uv2 {
                put_f32s(&mut body, uv);
            }
            section(&mut blob, b"UV2 ", &body);
        }

        if !self.flutter.is_empty() {
            if self.flutter.len() != self.positions.len() {
                return Err(format!(
                    "{} flutter values for {} vertices (one `_FLUTTER` per vertex expected)",
                    self.flutter.len(),
                    self.positions.len()
                ));
            }
            section(&mut blob, b"FLUT", &self.flutter);
        }

        if !self.markers.is_empty() {
            section(&mut blob, b"MRKR", &self.encode_markers()?);
        }
        if self.joint_bounds {
            section(&mut blob, b"JBND", &self.encode_joint_bounds()?);
        }
        let has_toon_attrs = self.toon_attrs.iter().any(|&a| a != [128, 255]);
        let has_toon_normals = !self.toon_normals.is_empty();
        if has_toon_attrs || has_toon_normals {
            let v = self.positions.len();
            if !self.toon_attrs.is_empty() && self.toon_attrs.len() != v {
                return Err(format!(
                    "{} toon attributes for {v} vertices",
                    self.toon_attrs.len()
                ));
            }
            if has_toon_normals && self.toon_normals.len() != v {
                return Err(format!(
                    "{} toon smooth normals for {v} vertices",
                    self.toon_normals.len()
                ));
            }
            let flags: u32 = if has_toon_normals {
                trino_core::toon::TOON_FLAG_NORMALS
            } else {
                0
            };
            let mut body = Vec::with_capacity(4 + v * 2 + if has_toon_normals { v * 3 } else { 0 });
            body.extend_from_slice(&flags.to_le_bytes());
            if self.toon_attrs.is_empty() {
                for _ in 0..v {
                    body.extend_from_slice(&[128, 255]);
                }
            } else {
                for a in &self.toon_attrs {
                    body.extend_from_slice(a);
                }
            }
            if has_toon_normals {
                for n in &self.toon_normals {
                    body.extend_from_slice(&[n[0] as u8, n[1] as u8, n[2] as u8]);
                }
            }
            section(&mut blob, b"TOON", &body);
        }

        if !self.surf.is_empty() {
            let v = self.positions.len();
            if self.surf.len() != v {
                return Err(format!(
                    "{} surface values for {v} vertices",
                    self.surf.len()
                ));
            }
            let mut body = Vec::with_capacity(8 + v * 4);
            body.extend_from_slice(&0u32.to_le_bytes());
            body.extend_from_slice(&self.surf_palette.to_le_bytes());
            body.extend_from_slice(self.surf.as_flattened());
            section(&mut blob, b"SURF", &body);
        }

        // Bounds over the bind pose and every sampled frame, evaluated by
        // the engine's own pose code (what the runtime will draw).
        let (center, radius, sub_spheres) = {
            let mesh = Mesh::from_tmdl(&blob).map_err(|e| format!("TMDL self-check: {e:?}"))?;
            let mut poses: Vec<Option<AnimRef>> = vec![None];
            for n in 0..mesh.clip_count() {
                let clip = mesh.clip(n).unwrap();
                for f in 0..clip.frame_count {
                    poses.push(Some(AnimRef::new(clip.id, f as f32 / clip.fps.max(1e-6))));
                }
            }
            let (c, r) = self.sphere(&mesh, &poses, None);
            // One per submesh, over the vertices its triangles use.
            let spheres: Vec<(Vec3, f32)> = if split {
                self.submeshes
                    .iter()
                    .map(|sub| {
                        let mut used = vec![false; self.positions.len()];
                        let (a, n) = (sub.first_index as usize, sub.index_count as usize);
                        for &i in &self.indices[a..a + n] {
                            used[i as usize] = true;
                        }
                        self.sphere(&mesh, &poses, Some(&used))
                    })
                    .collect()
            } else {
                Vec::new()
            };
            (c, r, spheres)
        };
        let mut body = Vec::new();
        put_f32s(&mut body, &[center.x, center.y, center.z, radius]);
        section(&mut blob, b"BNDS", &body);
        if split {
            let mut body = (self.submeshes.len() as u32).to_le_bytes().to_vec();
            for (sub, (c, r)) in self.submeshes.iter().zip(&sub_spheres) {
                let (a, n) = (sub.first_index as usize, sub.index_count as usize);
                let opaque = self.indices[a..a + n]
                    .iter()
                    .all(|&i| self.colors[i as usize][3] == 255);
                for w in [
                    sub.first_index,
                    sub.index_count,
                    sub.texture.unwrap_or(0),
                    sub.material,
                    opaque as u32,
                ] {
                    body.extend_from_slice(&w.to_le_bytes());
                }
                put_f32s(&mut body, &[c.x, c.y, c.z, *r]);
            }
            section(&mut blob, b"SUBM", &body);
            Mesh::from_tmdl(&blob).map_err(|e| format!("TMDL self-check (SUBM): {e:?}"))?;
        }
        Ok(blob)
    }

    /// The submeshes cover the index array, in order, in whole triangles,
    /// and fit the engine's limit.
    fn check_submeshes(&self) -> Result<(), String> {
        use trino_core::render3d::MAX_SUBMESHES;
        if self.submeshes.len() > MAX_SUBMESHES {
            return Err(format!(
                "{} materials exceed the engine limit of {MAX_SUBMESHES} submeshes per model — \
                 merge materials that look alike or split the model",
                self.submeshes.len()
            ));
        }
        let mut next = 0u32;
        for r in &self.submeshes {
            if r.first_index != next || r.index_count == 0 || r.index_count % 3 != 0 {
                return Err("submeshes must be whole triangles, in order, with no gaps".into());
            }
            next += r.index_count;
        }
        if next as usize != self.indices.len() {
            return Err("submeshes must cover every index".into());
        }
        Ok(())
    }

    /// The bounding sphere over the bind pose and every sampled frame of
    /// the vertices `keep` marks (all of them when `None`).
    fn sphere(&self, mesh: &Mesh, poses: &[Option<AnimRef>], keep: Option<&[bool]>) -> (Vec3, f32) {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        let mut posed: Vec<Vec3> = Vec::new();
        let mut skin = [Mat34::IDENTITY; POSE_JOINTS];
        for pose in poses {
            let joints = mesh.pose(*pose, &mut skin);
            for (i, p) in self.positions.iter().enumerate() {
                if keep.is_some_and(|k| !k[i]) {
                    continue;
                }
                let v = Vec3::new(p[0], p[1], p[2]);
                let mut candidates = [v; MAX_SKIN_WEIGHTS];
                if joints > 0 {
                    let j = self.skeleton.as_ref().unwrap().joint_of_vertex[i] as usize;
                    candidates = [skin[j].transform_point(v); MAX_SKIN_WEIGHTS];
                    // A blended vertex lies between its joints'
                    // positions (a convex combination): covering each
                    // covers it.
                    if let Some(&[j2, w]) = self.blend.get(i)
                        && w != 0
                    {
                        candidates[1] = skin[j2 as usize].transform_point(v);
                    }
                    if let Some(r) = self.wide.get(i) {
                        for k in 0..3 {
                            if r[3 + k] != 0 {
                                candidates[1 + k] = skin[r[k] as usize].transform_point(v);
                            }
                        }
                    }
                }
                for v in candidates {
                    for (k, c) in [v.x, v.y, v.z].into_iter().enumerate() {
                        lo[k] = lo[k].min(c);
                        hi[k] = hi[k].max(c);
                    }
                    posed.push(v);
                }
            }
        }
        let c = Vec3::new(
            (lo[0] + hi[0]) * 0.5,
            (lo[1] + hi[1]) * 0.5,
            (lo[2] + hi[2]) * 0.5,
        );
        let r = posed
            .iter()
            .map(|p| {
                let d = *p - c;
                (d.x * d.x + d.y * d.y + d.z * d.z).sqrt()
            })
            .fold(0.0f32, f32::max);
        (c, r * 1.001 + 1e-4)
    }
}

/// What the platform being baked for lets a skeleton hold (issue #178,
/// ADR 0055): [`trino_core::Caps::max_joints`] and
/// [`max_skin_weights`](trino_core::Caps::max_skin_weights) of its table.
/// A model past the joint limit fails the bake with a message naming the
/// model, the limit and the per-platform variant key; a model asking for
/// four weights where the platform takes two bakes its two strongest (the
/// console tier of the same skin).
#[derive(Clone, Debug, PartialEq)]
pub struct SkinBudget {
    pub max_joints: usize,
    pub max_weights: usize,
    /// The variant key of the platform (`pc`, `n64`, `3ds`, `web`): what
    /// the message points the author at.
    pub platform: &'static str,
    /// The model's logical path (`models/hero`), for messages.
    pub model: Option<String>,
}

impl SkinBudget {
    /// The PC and the Web: 128 joints, four weights.
    pub const WIDE: SkinBudget = SkinBudget {
        max_joints: MAX_JOINTS_WIDE,
        max_weights: MAX_SKIN_WEIGHTS,
        platform: "pc",
        model: None,
    };

    /// The budget of `platform`, from its [`trino_core::Caps`] table.
    pub fn of(platform: crate::Platform) -> SkinBudget {
        let caps = match platform {
            crate::Platform::Pc => trino_core::Caps::PC,
            crate::Platform::N64 => trino_core::Caps::N64,
            crate::Platform::N3ds => trino_core::Caps::N3DS,
            crate::Platform::Web => trino_core::Caps::WEB,
        };
        SkinBudget {
            max_joints: caps.max_joints as usize,
            max_weights: caps.max_skin_weights as usize,
            platform: match platform {
                crate::Platform::Pc => "pc",
                crate::Platform::N64 => "n64",
                crate::Platform::N3ds => "n3ds",
                crate::Platform::Web => "web",
            },
            model: None,
        }
    }

    /// The same budget for the model `logical` (`models/hero`).
    pub fn for_model(mut self, logical: &str) -> SkinBudget {
        self.model = Some(logical.to_string());
        self
    }

    /// The failure of a skeleton of `joints` joints, or `None` when it
    /// fits. A console's names the model, the limit and the variant key.
    pub fn check_joints(&self, joints: usize) -> Option<String> {
        if joints <= self.max_joints {
            return None;
        }
        let model = self.model.as_deref().unwrap_or("this model");
        Some(if self.max_joints < MAX_JOINTS_WIDE {
            let key = self.platform;
            let own = self
                .model
                .as_deref()
                .and_then(|m| m.strip_prefix("models/"));
            format!(
                "{model} has {joints} joints, over the {key} limit of {} (the PC and the Web \
                 take {MAX_JOINTS_WIDE}). Bake it for the PC and the Web only (`platforms = \
                 [\"pc\"]` in its `[models.{}]` entry) and give the {key} a model with at most \
                 {} joints as a per-platform variant: `platforms: {{ {key}: (model: \
                 \"models/{}_{key}\") }}` on the scene entity, variant key `{key}` (ADR 0009, \
                 ADR 0055)",
                self.max_joints,
                own.unwrap_or("<name>"),
                self.max_joints,
                own.unwrap_or("<name>"),
            )
        } else {
            format!(
                "{joints} joints exceed the engine limit of {} ({model}) — merge static parts \
                 into one object or drop helper bones",
                self.max_joints
            )
        })
    }
}

/// Bake options from the manifest's `[models.*]` entry.
#[derive(Clone, Debug)]
pub struct ModelOptions {
    /// What the platform being baked for lets a skeleton hold. Default
    /// [`SkinBudget::WIDE`] (the PC): the bake of a console passes its own
    /// ([`ModelDecl::options_for`](crate::manifest::ModelDecl::options_for)).
    pub budget: SkinBudget,
    /// Weights per vertex smooth skinning keeps: 2 (`skinning = "smooth"`,
    /// `SKW2`, the default) or 4 (`"smooth4"`, `SKW4`; a platform whose
    /// budget takes two bakes the two strongest). Only read with `smooth`.
    pub weights: usize,
    /// Clip sampling rate (frames per second).
    pub anim_fps: f32,
    /// Clip names that play once (clamp) instead of looping.
    pub once: Vec<String>,
    /// Textured model: keep UVs and bake this sprite (logical path) as the
    /// default texture. `None` = vertex colors only (textures are sampled
    /// into vertex colors at bake time).
    pub texture: Option<String>,
    /// Smooth skinning: keep the two strongest joint weights per vertex
    /// (`SKW2`) instead of snapping to the heaviest (rigid, the default).
    pub smooth: bool,
    /// Bake ambient occlusion into the vertex colors ([`crate::ao`]).
    pub ao: Option<crate::ao::AoBake>,
    /// Clips whose root motion the bake extracts (`ROOT`): the root joint's
    /// ground translation and turn leave the clip, which then plays in place
    /// while the game moves the entity by the track (issue #65).
    pub root_motion: Vec<String>,
    /// Timeline events per clip name: (seconds, event name) (`AEVT`).
    pub events: std::collections::BTreeMap<String, Vec<(f32, String)>>,
    /// Compress the clips (`ANMC`) within these bounds.
    pub anim_compression: Option<crate::anim_compress::Bounds>,
    /// Foot IK chains by joint name (`IKCH`).
    pub ik: Option<IkDecl>,
    /// Explicit helper joint rules by helper joint name (`HLPR`, issue #396).
    pub helpers: std::collections::BTreeMap<String, HelperDecl>,
    /// Add ready-made helper rules for standard VRM 1.0 humanoid helper names
    /// present in the skeleton (`twist_forearm_l/r`, `twist_upperarm_l/r`,
    /// `help_elbow_l/r`, `help_knee_l/r`, `help_wrist_l/r`, `help_shoulder_l/r`).
    /// Explicit rules in [`helpers`](Self::helpers) override them.
    pub humanoid_helpers: bool,
    /// Whether this target bakes `HLPR` (PC and Web: `true`; consoles: `false`).
    pub bake_helpers: bool,
    /// Spring chains by name (`SPRG`, issue #399).
    pub springs: std::collections::BTreeMap<String, crate::springs::SpringDecl>,
    /// The body's shapes the chains stay out of, by group.
    pub colliders: std::collections::BTreeMap<String, Vec<crate::springs::ColliderDecl>>,
    /// Whether this target bakes `SPRG` (all but the N64).
    pub bake_springs: bool,
    /// Grade the vertex colors through this `TLUT` blob (the consoles'
    /// color grading, [`crate::lut`]), after the AO.
    pub grading: Option<Vec<u8>>,
    /// The surface palette the model names (issue #367,
    /// [`crate::palette`]): its surface values are read, and baked as
    /// `SURF` or, for a console, into the vertex colors and slots (before
    /// `grading`).
    pub palette: Option<crate::palette::PaletteBake>,
    /// Mirror right-handed glTF geometry, skeleton and clips across X
    /// (`S = diag(-1, 1, 1)`, issue #171) so models match Blender in Trino's
    /// left-handed world. Default `false`. A fake object (`.prim.ron`) is
    /// built in the engine's own frame and ignores it.
    pub mirror_x: bool,
    /// Keep the primitives of each glTF **material** as an index range of
    /// their own (TMDL `SUBM`, issue #177, ADR 0059) instead of merging
    /// them. Default `false`: a model bakes as it always did. With one
    /// material used (or none), no section is written.
    pub submeshes: bool,
    /// A baked texture per material, for `submeshes`: the glTF material's
    /// name, or `#<index>` (`#default` for the material a primitive without
    /// one gets), to a sprite logical path. A material left out takes the
    /// model's `texture`, if any, else its vertex colors.
    pub textures: std::collections::BTreeMap<String, String>,
    /// Keep the UVs of a model without a texture of its own: its maps
    /// (`[models.x] maps`, issue #365) are read by them. Not on the consoles,
    /// which draw no maps (`ModelDecl::options_for`).
    pub keep_uvs: bool,
    /// Bake a box per joint (`JBND`, issue #180). Default `false`: a model
    /// without it bakes byte for byte as before.
    pub joint_bounds: bool,
    /// The strip along the sharp edges (`relief_edges`, issue #368). A level
    /// of detail (`simplify`) is cut without it.
    pub relief: Option<crate::relief::ReliefBake>,
    /// Write the PC/Web `TOON` section when `_RAMP`/`_LINE` attributes or
    /// `outline_normals` are present. `false` for console bakes (N64, 3DS).
    pub write_toon: bool,
    /// Compute welded smooth normals averaged over coincident positions and
    /// store them in TMDL `TOON` (`TOON_FLAG_NORMALS`, PC/Web only, issue #400).
    pub outline_normals: bool,
    /// Optional baked inverted-hull outline shell appended as ordinary
    /// triangles on console bakes (N64 / 3DS, issue #400).
    pub outline_hull: Option<OutlineHullDecl>,
    /// Bake a level of detail instead of the mesh itself (`lods`, issue
    /// #376): the mesh simplified within an error in metres.
    pub simplify: Option<crate::simplify::SimplifyOptions>,
}

/// Console baked inverted-hull outline (`[models.*] outline_hull`, issue #400).
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutlineHullDecl {
    /// Outward push along welded smooth normals, in centimeters (e.g. `0.8`).
    pub width_cm: f32,
    /// Solid vertex color `[r, g, b]` of the baked hull.
    pub color: [u8; 3],
}

impl Default for ModelOptions {
    fn default() -> Self {
        ModelOptions {
            budget: SkinBudget::WIDE,
            weights: 2,
            anim_fps: 15.0,
            once: Vec::new(),
            texture: None,
            smooth: false,
            ao: None,
            grading: None,
            palette: None,
            root_motion: Vec::new(),
            events: Default::default(),
            anim_compression: None,
            ik: None,
            helpers: Default::default(),
            humanoid_helpers: false,
            bake_helpers: true,
            springs: Default::default(),
            colliders: Default::default(),
            bake_springs: true,
            mirror_x: false,
            submeshes: false,
            textures: Default::default(),
            keep_uvs: false,
            joint_bounds: false,
            relief: None,
            write_toon: true,
            outline_normals: false,
            outline_hull: None,
            simplify: None,
        }
    }
}

impl ModelOptions {
    /// The sprite a glTF material draws with under [`ModelOptions::textures`]:
    /// by name, then by `#<index>` (`#default` without a material).
    fn material_texture(&self, name: Option<&str>, index: Option<usize>) -> Option<&str> {
        if !self.submeshes || self.textures.is_empty() {
            return None;
        }
        let by_name = name.and_then(|n| self.textures.get(n));
        let by_index = match index {
            Some(i) => self.textures.get(&format!("#{i}")),
            None => self.textures.get("#default"),
        };
        by_name.or(by_index).map(String::as_str)
    }
}

/// The manifest's `ik`: legs of joint names `[hip, knee, foot]` (`left`,
/// `right`) and the joint that drops for the lower foot (`pelvis`).
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IkDecl {
    #[serde(default)]
    pub pelvis: Option<String>,
    #[serde(default)]
    pub left: Option<[String; 3]>,
    #[serde(default)]
    pub right: Option<[String; 3]>,
}

/// One helper joint rule in `[models.<name>.helpers]` (issue #396, ADR 0114).
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum HelperDecl {
    /// Extract a share of `from`'s local twist around `axis` (`"x"|"y"|"z"`).
    Twist {
        from: String,
        axis: String,
        share: f32,
    },
    /// Look up `from`'s bend angle (degrees) for a local translation offset
    /// (cm) and an optional scale multiplier.
    Bend {
        from: String,
        at: Vec<(f32, [f32; 3])>,
        #[serde(default)]
        scale: Vec<(f32, [f32; 3])>,
    },
}

impl HelperDecl {
    pub fn from_joint(&self) -> &str {
        match self {
            HelperDecl::Twist { from, .. } | HelperDecl::Bend { from, .. } => from,
        }
    }
}

/// Resolved helper joint rule ready to bake into TMDL `HLPR`.
#[derive(Clone, Debug, PartialEq)]
pub enum HelperRuleData {
    Twist {
        target: u8,
        from: u8,
        axis: trino_core::anim::helpers::TwistAxis,
        share: f32,
    },
    Bend {
        target: u8,
        from: u8,
        /// `(angle_rad, offset_m)` strictly ascending by angle.
        at: Vec<(f32, [f32; 3])>,
        /// Optional `(angle_rad, scale)` strictly ascending by angle.
        scale: Vec<(f32, [f32; 3])>,
    },
}

/// Ready-made rules for standard VRM 1.0 humanoid helper joints
/// (`humanoid_helpers = true`), in the standard skeleton's axes: a joint's
/// `+Y` runs along its bone and a turn about `+X` bends it, toward `+Z`
/// (elbow and knee alike). A skeleton with other axes writes its own rules.
///
/// - Twists read the turn about the bone. The upper arm's is negative: its
///   helper hangs from the arm that turns, and takes half of it back.
/// - An elbow and a knee move out of the bend, along the outside of the
///   angle between the two bones: `y (1 - cos a) - z sin a`.
/// - A wrist and a shoulder bend to every side, so theirs only go along the
///   bone, which no side changes.
pub fn humanoid_helper_rules() -> Vec<(&'static str, HelperDecl)> {
    let twist = |from: &str, share: f32| HelperDecl::Twist {
        from: from.into(),
        axis: "y".into(),
        share,
    };
    let bend = |from: &str, at: [(f32, [f32; 3]); 2]| HelperDecl::Bend {
        from: from.into(),
        at: [(0.0, [0.0; 3])].into_iter().chain(at).collect(),
        scale: Vec::new(),
    };
    let elbow = [(90.0, [0.0, 0.6, -0.6]), (150.0, [0.0, 1.7, -0.5])];
    let knee = [(90.0, [0.0, 0.8, -0.8]), (150.0, [0.0, 2.1, -0.6])];
    let wrist = [(60.0, [0.0, 0.2, 0.0]), (90.0, [0.0, 0.4, 0.0])];
    let shoulder = [(90.0, [0.0, 0.8, 0.0]), (150.0, [0.0, 1.4, 0.0])];
    vec![
        ("twist_forearm_l", twist("leftHand", 0.5)),
        ("twist_forearm_r", twist("rightHand", 0.5)),
        ("twist_upperarm_l", twist("leftUpperArm", -0.5)),
        ("twist_upperarm_r", twist("rightUpperArm", -0.5)),
        ("help_elbow_l", bend("leftLowerArm", elbow)),
        ("help_elbow_r", bend("rightLowerArm", elbow)),
        ("help_knee_l", bend("leftLowerLeg", knee)),
        ("help_knee_r", bend("rightLowerLeg", knee)),
        ("help_wrist_l", bend("leftHand", wrist)),
        ("help_wrist_r", bend("rightHand", wrist)),
        ("help_shoulder_l", bend("leftUpperArm", shoulder)),
        ("help_shoulder_r", bend("rightUpperArm", shoulder)),
    ]
}

/// Convert a model master into a TMDL blob with default options.
pub fn bake_model_tmdl(path: &Path) -> Result<Vec<u8>, String> {
    bake_model(path, &ModelOptions::default())
}

/// Convert a model master (`.gltf`/`.glb`, or a `.prim.ron` placeholder)
/// into a TMDL blob.
pub fn bake_model(path: &Path, opts: &ModelOptions) -> Result<Vec<u8>, String> {
    bake_model_measured(path, opts).map(|(blob, _)| blob)
}

/// [`bake_model`], and for a generated level of detail
/// ([`ModelOptions::simplify`]) how far it is from the full mesh, in metres
/// ([`crate::simplify`]).
pub fn bake_model_measured(
    path: &Path,
    opts: &ModelOptions,
) -> Result<(Vec<u8>, Option<f32>), String> {
    finish_model(path, &full_mesh(path, opts)?, opts)
}

/// What the first half of a model's bake gives the second.
struct FullMesh {
    data: MeshData,
    /// For a level's bake: the furthest the model's relief strip, which the
    /// level is without, moves a point.
    relief_reach: f32,
}

/// The first half of a model's bake: its master read, its occlusion traced.
/// Every level of detail is cut from this same mesh, so a model with `lods`
/// makes it once ([`ModelSources`]).
fn full_mesh(path: &Path, opts: &ModelOptions) -> Result<FullMesh, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    // A glTF with one material that has its own texture (`submeshes`): the
    // model's texture, when the manifest names none.
    let mut gltf_texture = None;
    let mut data = if name.ends_with(".prim.ron") {
        // Built in the engine's frame: no handedness to convert, so
        // `mirror_x` does not apply.
        crate::primitive::Primitive::load(path)?.build()
    } else {
        let mut data = load_gltf(path, opts)?;
        gltf_texture = data.texture;
        data.optimize_vertex_order();
        data
    };
    apply_clip_meta(&mut data, opts).map_err(|e| err(&e))?;
    // Before the occlusion, which sees the stones the strip stands out as.
    // A level is cut without it, and is this far from the model with it.
    let mut relief_reach = 0.0;
    if let Some(relief) = &opts.relief {
        if opts.simplify.is_none() {
            crate::relief::apply(&mut data, relief).map_err(|e| err(&e))?;
            data.optimize_vertex_order();
        } else {
            let mut cut = data.clone();
            relief_reach = crate::relief::apply(&mut cut, relief)
                .map_err(|e| err(&e))?
                .largest;
        }
    }
    if let Some(ao) = &opts.ao {
        crate::ao::bake_vertex_ao(&mut data, ao);
    }
    if let Some(palette) = &opts.palette {
        apply_palette(&mut data, palette).map_err(|e| err(&e))?;
    }
    data.texture = opts
        .texture
        .as_deref()
        .map(trino_core::asset_id)
        .or(gltf_texture);
    drop_unused_uvs(&mut data, opts);
    Ok(FullMesh { data, relief_reach })
}

/// UVs ride along when the model or one of its submeshes is textured, and
/// on a palette model: its surfaces are sampled by them.
fn drop_unused_uvs(data: &mut MeshData, opts: &ModelOptions) {
    let ranged = data.submeshes.iter().any(|r| r.texture.is_some());
    data.keep_uvs = opts.keep_uvs;
    if data.texture.is_none() && !ranged && !opts.keep_uvs && data.surf.is_empty() {
        data.uvs.clear();
    }
}

/// The second half: a level cut from it when `opts` asks for one, what the
/// vertices that are left need, and the bytes.
fn finish_model(
    path: &Path,
    full: &FullMesh,
    opts: &ModelOptions,
) -> Result<(Vec<u8>, Option<f32>), String> {
    let (data, error) = cut(full, opts);
    Ok((dress(path, data, opts)?, error))
}

/// The mesh a bake keeps of the full one: itself, or the level of detail
/// `opts` asks for, and how far that level is from it.
fn cut(full: &FullMesh, opts: &ModelOptions) -> (MeshData, Option<f32>) {
    let mut data = full.data.clone();
    // A level is cut from the full mesh with its occlusion, and before what
    // is made of the vertices that are left (a graded color, an outline).
    let mut error = None;
    if let Some(level) = &opts.simplify {
        let made = crate::simplify::simplify(&data, level);
        data = made.mesh;
        error = Some(made.error + full.relief_reach);
    }
    (data, error)
}

/// What is made of the vertices that are left, and the bytes.
fn dress(path: &Path, mut data: MeshData, opts: &ModelOptions) -> Result<Vec<u8>, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    if let Some(blob) = &opts.grading {
        let lut = trino_core::Lut::parse(blob).map_err(|e| err(&format!("grading: {e:?}")))?;
        crate::lut::grade_mesh(&mut data, &lut);
    }
    data.anim_compression = opts.anim_compression;
    data.joint_bounds = opts.joint_bounds;
    if opts.write_toon && opts.outline_normals {
        data.compute_outline_normals();
    }
    if let Some(hull) = opts.outline_hull {
        data.append_outline_hull(hull).map_err(|e| err(&e))?;
    }
    if !opts.write_toon {
        data.toon_attrs.clear();
        data.toon_normals.clear();
    }
    data.encode().map_err(|e| err(&e))
}

/// A console's palette model baked up to where its palette is folded into
/// its colors, its surfaces kept: what an instance's paint goes over (issue
/// #372), `opts` being that console's.
pub(crate) fn surfaces_mesh(path: &Path, opts: &ModelOptions) -> Result<MeshData, String> {
    let mut kept = opts.clone();
    if let Some(palette) = &mut kept.palette {
        palette.console = None;
    }
    Ok(cut(&full_mesh(path, &kept)?, &kept).0)
}

/// The rest of that console's bake over [`surfaces_mesh`], with `surf` as
/// the model's surfaces: each entry's mean color, its dirt and occlusion in
/// the vertex colors, its tint group in the color slots.
pub(crate) fn folded_model(
    path: &Path,
    mesh: &MeshData,
    opts: &ModelOptions,
    surf: &[[u8; 4]],
) -> Result<Vec<u8>, String> {
    let console = (opts.palette.as_ref())
        .and_then(|p| p.console.as_deref())
        .ok_or_else(|| format!("{}: no palette to fold", path.display()))?;
    let mut data = mesh.clone();
    data.surf = surf.to_vec();
    fold_palette(&mut data, console);
    drop_unused_uvs(&mut data, opts);
    dress(path, data, opts)
}

/// The full meshes of a manifest's models while their levels of detail are
/// made (issue #376): a model and its levels read the master and trace its
/// occlusion once between them, whichever thread comes first.
pub struct ModelSources {
    /// By the name of the model the levels are of; only models with levels.
    of: BTreeMap<String, Source>,
    read: AtomicUsize,
}

struct Source {
    /// Its bakes still to come: the mesh goes with the last.
    left: AtomicUsize,
    /// By the options that made each: a master's own, and another's of a
    /// platform's override.
    mesh: Mutex<Vec<(String, Arc<FullMesh>)>>,
}

impl ModelSources {
    /// For a bake of the models `names` of `manifest`. Say
    /// [`done`](Self::done) after each.
    pub fn new<'a>(
        manifest: &crate::Manifest,
        names: impl IntoIterator<Item = &'a str>,
    ) -> ModelSources {
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        for name in names {
            *count.entry(Self::whole(manifest, name).into()).or_default() += 1;
        }
        let of = count.into_iter().filter(|(_, n)| *n > 1);
        let source = |n| Source {
            left: AtomicUsize::new(n),
            mesh: Mutex::new(Vec::new()),
        };
        ModelSources {
            of: of.map(|(name, n)| (name, source(n))).collect(),
            read: AtomicUsize::new(0),
        }
    }

    /// How many masters with levels it has read.
    pub fn read(&self) -> usize {
        self.read.load(Ordering::Relaxed)
    }

    fn whole<'a>(manifest: &'a crate::Manifest, name: &'a str) -> &'a str {
        let decl = manifest.models.get(name);
        decl.and_then(|d| d.generated.as_ref())
            .map_or(name, |g| g.of.as_str())
    }

    /// [`bake_model_measured`] of the model `name`, from `path`.
    pub fn bake(
        &self,
        manifest: &crate::Manifest,
        name: &str,
        path: &Path,
        opts: &ModelOptions,
    ) -> Result<(Vec<u8>, Option<f32>), String> {
        let Some(source) = self.of.get(Self::whole(manifest, name)) else {
            return bake_model_measured(path, opts);
        };
        // What only the second half reads.
        let first = ModelOptions {
            simplify: None,
            grading: None,
            // (It differs in whose message a wrong mesh would be.)
            budget: SkinBudget {
                model: None,
                ..opts.budget.clone()
            },
            ..opts.clone()
        };
        // The strip is in the model's mesh and not in its levels'.
        let strip = opts.relief.is_some() && opts.simplify.is_none();
        let key = format!("{} {strip} {first:?}", path.display());
        let mesh = {
            let mut slot = source.mesh.lock().unwrap_or_else(|p| p.into_inner());
            match slot.iter().find(|(k, _)| *k == key) {
                Some((_, mesh)) => mesh.clone(),
                None => {
                    self.read.fetch_add(1, Ordering::Relaxed);
                    let mesh = Arc::new(full_mesh(path, opts)?);
                    slot.push((key, mesh.clone()));
                    mesh
                }
            }
        };
        finish_model(path, &mesh, opts)
    }

    /// The model `name` needs its mesh no more, baked or kept.
    pub fn done(&self, manifest: &crate::Manifest, name: &str) {
        if let Some(source) = self.of.get(Self::whole(manifest, name))
            && source.left.fetch_sub(1, Ordering::AcqRel) == 1
        {
            source
                .mesh
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
        }
    }
}

/// Check a palette model's surface values against the palette and, for a
/// console, fold them into the vertex colors and color slots.
fn apply_palette(data: &mut MeshData, palette: &crate::palette::PaletteBake) -> Result<(), String> {
    let v = data.positions.len();
    // A fake object has no attributes: entry 0.
    if data.surf.is_empty() {
        data.surf = vec![[0, 0, 255, 0]; v];
        data.surf_facts.none = v;
    }
    if data.surf.len() != v {
        return Err(format!(
            "{} surface values for {v} vertices",
            data.surf.len()
        ));
    }
    // The palette's tint groups are the color slots, and toon shading needs
    // the vertex stream the surfaces take (ADR 0123).
    if data.slots.iter().any(|&s| s != 0) {
        return Err(
            "a palette model has painted color slots (`_SLOT`): the palette's tint groups are its slots"
                .into(),
        );
    }
    if data.toon_attrs.iter().any(|&a| a != [128, 255]) {
        return Err("a palette model has toon attributes (`_RAMP`, `_LINE`)".into());
    }
    if data.surf_facts.between > 0 {
        return Err(format!(
            "{} vertices have an entry between two surfaces (`_ENTRY` or `_SURF` is not a whole \
             number): an entry is set per face, after any subdivision, never interpolated",
            data.surf_facts.between
        ));
    }
    let mut missing = std::collections::BTreeMap::new();
    for s in &data.surf {
        if !palette.has(s[0]) {
            *missing.entry(s[0]).or_insert(0usize) += 1;
        }
    }
    if !missing.is_empty() {
        let list: Vec<String> = missing
            .iter()
            .map(|(e, n)| format!("index {e} ({n} vertices)"))
            .collect();
        let has: Vec<String> = palette
            .surfaces
            .iter()
            .map(|(i, name)| format!("{i} `{name}`"))
            .collect();
        return Err(format!(
            "vertices name surfaces `{}` does not have: {}; it has {}",
            palette.logical,
            list.join(", "),
            has.join(", ")
        ));
    }
    let tris = data.indices.len() / 3;
    if tris > trino_core::palette::MAX_PALETTE_TRIS {
        return Err(format!(
            "a palette model has {tris} triangles: at most {} (split it into models)",
            trino_core::palette::MAX_PALETTE_TRIS
        ));
    }
    if let Some(console) = &palette.console {
        fold_palette(data, console);
    } else {
        data.surf_palette = trino_core::asset_id(&palette.logical);
    }
    Ok(())
}

/// A console holds no palette: each vertex takes its surface's colors.
fn fold_palette(data: &mut MeshData, console: &crate::palette::ConsoleColors) {
    data.slots.clear();
    data.slots.reserve(data.surf.len());
    for (color, surf) in data.colors.iter_mut().zip(&data.surf) {
        let (c, slot) = console.apply(*color, *surf);
        *color = c;
        data.slots.push(slot);
    }
    data.surf.clear();
}

/// Where a palette model's surface values come from (`model inspect`).
pub fn surf_facts(path: &Path, opts: &ModelOptions) -> Result<SurfFacts, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let mut data = if name.ends_with(".prim.ron") {
        crate::primitive::Primitive::load(path)?.build()
    } else {
        load_gltf(path, opts)?
    };
    if data.surf.is_empty() {
        data.surf_facts.none = data.positions.len();
    }
    Ok(data.surf_facts)
}

/// A file's surface values and where they came from ([`file_masks`]).
pub type FileMasks = (Vec<[u8; 4]>, SurfFacts);

/// The surface masks a glTF carries (`_ENTRY` with `_DIRT`, `_OCCL` and
/// `_WET`, or `_SURF`), a value a vertex of the file, whether or not a palette
/// reads them; `None` when no primitive has any (`model inspect`).
pub fn file_masks(path: &Path) -> Result<Option<FileMasks>, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let gltf::Gltf { document, blob } = gltf::Gltf::open(path).map_err(|e| err(&e))?;
    let buffers = gltf::import_buffers(&document, path.parent(), blob).map_err(|e| err(&e))?;
    let buf = |b: gltf::Buffer| buffers.get(b.index()).map(|d| &d.0[..]);
    let mut out = FileMasks::default();
    for primitive in document.meshes().flat_map(|m| m.primitives()) {
        let Some(positions) = primitive.get(&gltf::Semantic::Positions) else {
            continue;
        };
        let surf =
            read_surf(&primitive, buf, None, positions.count(), &mut out.1).map_err(|e| err(&e))?;
        out.0.extend(surf);
    }
    Ok((out.1.attributes > 0).then_some(out))
}

/// A master's triangles as the bake reads them (glTF node transforms
/// applied, fake objects built), before any vertex reordering: the
/// collision bake's input.
pub fn load_mesh(path: &Path) -> Result<MeshData, String> {
    load_mesh_with(path, &ModelOptions::default())
}

/// [`load_mesh`] with the model's bake options (notably `mirror_x`, so a
/// mirrored glTF's collision mesh matches its visual mesh).
pub fn load_mesh_with(path: &Path, opts: &ModelOptions) -> Result<MeshData, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    if name.ends_with(".prim.ron") {
        Ok(crate::primitive::Primitive::load(path)?.build())
    } else {
        load_gltf(path, opts)
    }
}

/// What compressing a model's clips within `bounds` gives (whether the
/// manifest asks for it or not): `model inspect --compressed`.
pub fn compression_report(
    path: &Path,
    opts: &ModelOptions,
    bounds: &crate::anim_compress::Bounds,
) -> Result<Vec<crate::anim_compress::ClipReport>, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    if path.to_string_lossy().ends_with(".prim.ron") {
        return Ok(Vec::new()); // fake objects have no clips
    }
    let mut data = load_gltf(path, opts)?;
    apply_clip_meta(&mut data, opts).map_err(|e| err(&e))?;
    let Some(skel) = &data.skeleton else {
        return Ok(Vec::new());
    };
    crate::anim_compress::encode(skel, bounds)
        .map(|(_, r)| r)
        .map_err(|e| err(&e))
}

/// The sound an event carries: `sfx:<name>` plays `sounds/<name>` (0 =
/// none).
pub fn event_sound(name: &str) -> u32 {
    name.strip_prefix("sfx:")
        .map_or(0, |s| trino_core::asset_id(&format!("sounds/{s}")))
}

/// Attach the manifest's clip metadata: events on their clips, and root
/// motion out of the root joint of the clips that ask for it.
pub fn apply_clip_meta(data: &mut MeshData, opts: &ModelOptions) -> Result<(), String> {
    if let Some(ik) = &opts.ik {
        if data.skeleton.is_none() {
            return Err("ik needs a skeleton".into());
        }
        let names = &data.joint_names;
        let find = |n: &str| {
            names
                .iter()
                .position(|x| x == n)
                .map(|i| i as u8)
                .ok_or_else(|| format!("ik: no joint `{n}` (joints: {})", names.join(", ")))
        };
        let mut legs = Vec::new();
        for leg in [&ik.left, &ik.right].into_iter().flatten() {
            legs.push([find(&leg[0])?, find(&leg[1])?, find(&leg[2])?]);
        }
        if legs.is_empty() {
            return Err("ik: name a `left` or a `right` leg".into());
        }
        let pelvis = ik.pelvis.as_deref().map(find).transpose()?;
        // The runtime's own validation (each leg descends hip -> knee -> foot).
        let skel = data.skeleton.as_ref().unwrap();
        let parent = |j: usize| {
            let p = skel.joints.get(j)?.parent;
            (p >= 0).then_some(p as usize)
        };
        let mut body = vec![legs.len() as u8, pelvis.unwrap_or(0xFF)];
        for l in &legs {
            body.extend_from_slice(l);
        }
        if trino_core::anim::ik::Chains::parse(&body, skel.joints.len(), &parent).is_none() {
            return Err("ik: each leg must go down the hierarchy hip -> knee -> foot".into());
        }
        data.ik = Some((pelvis, legs));
    }
    if opts.bake_helpers && (!opts.helpers.is_empty() || opts.humanoid_helpers) {
        resolve_helpers(data, opts)?;
    }
    if opts.bake_springs && !opts.springs.is_empty() {
        let skel = data.skeleton.as_ref().ok_or("springs need a skeleton")?;
        let (names, mirror) = (&data.joint_names, opts.mirror_x);
        data.springs = Some(crate::springs::resolve(
            skel,
            names,
            &opts.springs,
            &opts.colliders,
            mirror,
        )?);
    }
    if opts.root_motion.is_empty() && opts.events.is_empty() {
        return Ok(());
    }
    let Some(skel) = data.skeleton.as_mut() else {
        return Err("root_motion/events need an animated model (it has no skeleton)".into());
    };
    let names: Vec<String> = skel.clips.iter().map(|c| c.name.clone()).collect();
    let missing = |n: &String| {
        format!(
            "clip `{n}` is not in this model (clips: {})",
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        )
    };
    for n in opts.root_motion.iter().chain(opts.events.keys()) {
        if !names.contains(n) {
            return Err(missing(n));
        }
    }
    let root = skel
        .joints
        .iter()
        .position(|j| j.parent < 0)
        .ok_or("the skeleton has no root joint")?;
    for clip in &mut skel.clips {
        if let Some(list) = opts.events.get(&clip.name) {
            let dur = clip.duration();
            let mut events = Vec::new();
            for (t, name) in list {
                if !(*t >= 0.0 && *t <= dur + 1e-4) {
                    return Err(format!(
                        "event `{name}` at {t} s is past the end of clip `{}` ({dur:.3} s)",
                        clip.name
                    ));
                }
                // A loop's end is its start again: one time, fired once.
                let t = if clip.looping && *t >= dur - 1e-4 {
                    0.0
                } else {
                    t.min(dur)
                };
                events.push((t, name.clone()));
            }
            events.sort_by(|a, b| a.0.total_cmp(&b.0));
            clip.events = events;
        }
        if opts.root_motion.contains(&clip.name) {
            clip.root = Some(extract_root_motion(&mut clip.frames, root));
        }
    }
    Ok(())
}

/// Resolve `[models.<name>.helpers]` and `humanoid_helpers` into joint-index
/// rules on `data.helpers`.
fn resolve_helpers(data: &mut MeshData, opts: &ModelOptions) -> Result<(), String> {
    use std::collections::{BTreeMap, HashSet};
    use trino_core::anim::helpers::{MAX_BEND_KEYS, MAX_HELPERS, TwistAxis};

    if data.skeleton.is_none() {
        return Err(if opts.helpers.is_empty() {
            "humanoid_helpers needs a skeleton".into()
        } else {
            "helpers need a skeleton".into()
        });
    }
    let names = &data.joint_names;
    let find = |role: &str, n: &str| {
        names
            .iter()
            .position(|x| x == n)
            .map(|i| i as u8)
            .ok_or_else(|| {
                format!(
                    "helpers: {role} joint `{n}` is not in this model (joints: {})",
                    names.join(", ")
                )
            })
    };

    let mut effective: BTreeMap<String, HelperDecl> = BTreeMap::new();
    if opts.humanoid_helpers {
        for (helper_name, decl) in humanoid_helper_rules() {
            if names.iter().any(|j| j == helper_name)
                && names.iter().any(|j| j == decl.from_joint())
            {
                effective.insert(helper_name.to_string(), decl);
            }
        }
    }
    for (k, v) in &opts.helpers {
        effective.insert(k.clone(), v.clone());
    }
    if effective.is_empty() {
        return Ok(());
    }
    if effective.len() > MAX_HELPERS {
        return Err(format!(
            "helpers: {} rules exceed the engine limit of {MAX_HELPERS}",
            effective.len()
        ));
    }

    let targets: HashSet<&str> = effective.keys().map(String::as_str).collect();
    let mut rules = Vec::with_capacity(effective.len());
    for (helper_name, decl) in &effective {
        let target = find("helper", helper_name)?;
        let from_name = decl.from_joint();
        let from = find("source", from_name)?;
        if target == from {
            return Err(format!(
                "helpers: `{helper_name}` cannot drive itself (`from = \"{from_name}\"`)"
            ));
        }
        if targets.contains(from_name) {
            return Err(format!(
                "helpers: `{helper_name}` reads from `{from_name}`, which is itself a helper"
            ));
        }
        match decl {
            HelperDecl::Twist { axis, share, .. } => {
                let axis = TwistAxis::parse(axis).ok_or_else(|| {
                    format!(
                        "helpers: `{helper_name}` has unknown axis `{axis}` (expected \"x\", \"y\" or \"z\")"
                    )
                })?;
                if !share.is_finite() {
                    return Err(format!("helpers: `{helper_name}` has non-finite share"));
                }
                rules.push(HelperRuleData::Twist {
                    target,
                    from,
                    axis,
                    share: *share,
                });
            }
            HelperDecl::Bend { at, scale, .. } => {
                if at.is_empty() || at.len() > MAX_BEND_KEYS {
                    return Err(format!(
                        "helpers: `{helper_name}` has {} `at` entries (expected 1..={MAX_BEND_KEYS})",
                        at.len()
                    ));
                }
                if scale.len() > MAX_BEND_KEYS {
                    return Err(format!(
                        "helpers: `{helper_name}` has {} `scale` entries (expected 0..={MAX_BEND_KEYS})",
                        scale.len()
                    ));
                }
                let convert = |table: &[(f32, [f32; 3])],
                               field: &str,
                               to_meters: bool|
                 -> Result<Vec<(f32, [f32; 3])>, String> {
                    let mut out = Vec::with_capacity(table.len());
                    let mut prev = -1.0f32;
                    for (i, &(deg, vals)) in table.iter().enumerate() {
                        if !deg.is_finite() || !vals.iter().all(|v| v.is_finite()) {
                            return Err(format!(
                                "helpers: `{helper_name}`.{field} has a non-finite value"
                            ));
                        }
                        if deg < 0.0 || (i > 0 && deg <= prev) {
                            return Err(format!(
                                "helpers: `{helper_name}`.{field} angles must be non-negative and strictly ascending"
                            ));
                        }
                        prev = deg;
                        let mut v = if to_meters {
                            [vals[0] * 0.01, vals[1] * 0.01, vals[2] * 0.01]
                        } else {
                            vals
                        };
                        if to_meters && opts.mirror_x {
                            v[0] = neg(v[0]);
                        }
                        out.push((deg.to_radians(), v));
                    }
                    Ok(out)
                };
                let at_rad = convert(at, "at", true)?;
                let scale_rad = convert(scale, "scale", false)?;
                rules.push(HelperRuleData::Bend {
                    target,
                    from,
                    at: at_rad,
                    scale: scale_rad,
                });
            }
        }
    }
    data.helpers = rules;
    Ok(())
}

/// Take the root's ground motion (x, z and the turn about +Y, from frame 0)
/// out of `frames`, leaving the root where frame 0 had it: the track.
pub fn extract_root_motion(frames: &mut [Vec<Trs>], root: usize) -> Vec<[f32; 3]> {
    let yaw_of = |r: [f32; 4]| {
        // The rotated +Z axis's heading.
        let [x, y, z, w] = r;
        let fx = 2.0 * (x * z + w * y);
        let fz = 1.0 - 2.0 * (x * x + y * y);
        fx.atan2(fz)
    };
    let Some(first) = frames.first().map(|f| f[root]) else {
        return Vec::new();
    };
    let yaw0 = yaw_of(first.r);
    let mut last = 0.0f32;
    let mut track = Vec::with_capacity(frames.len());
    for frame in frames.iter_mut() {
        let trs = &mut frame[root];
        // Unwrap the heading so a full turn keeps counting.
        let mut d = yaw_of(trs.r) - yaw0;
        while d - last > std::f32::consts::PI {
            d -= std::f32::consts::TAU;
        }
        while d - last < -std::f32::consts::PI {
            d += std::f32::consts::TAU;
        }
        last = d;
        track.push([trs.t[0] - first.t[0], trs.t[2] - first.t[2], d]);
        trs.t[0] = first.t[0];
        trs.t[2] = first.t[2];
        if d != 0.0 {
            // Turn the root back by d about +Y: q' = Ry(-d) * q.
            let (s, c) = ((-d * 0.5).sin(), (-d * 0.5).cos());
            let [x, y, z, w] = trs.r;
            trs.r = normalize_quat([c * x + s * z, c * y + s * w, c * z - s * x, c * w - s * y]);
        }
    }
    track
}

/// Animation clip names of a model master (the TMDL stores only their
/// hashes). Cheap: reads the glTF JSON without decoding buffers.
pub fn clip_names(path: &Path) -> Vec<String> {
    let Ok(gltf) = gltf::Gltf::open(path) else {
        return Vec::new();
    };
    gltf.animations()
        .enumerate()
        .map(|(i, a)| {
            a.name()
                .map(String::from)
                .unwrap_or_else(|| format!("anim{i}"))
        })
        .collect()
}

/// The glTF materials' names by material index (the `submeshes` bake's
/// `textures` keys; `#<index>` for one without a name). Empty for a file that
/// is not a glTF. Tools only: the TMDL keeps the index.
pub fn material_names(path: &Path) -> Vec<String> {
    let Ok(gltf) = gltf::Gltf::open(path) else {
        return Vec::new();
    };
    gltf.materials()
        .enumerate()
        .map(|(i, m)| {
            m.name()
                .map(String::from)
                .unwrap_or_else(|| format!("#{i}"))
        })
        .collect()
}

/// A glTF file's buffers, wherever they are (in the `.glb`, inline, beside
/// it), for a tool that writes the file again.
pub fn gltf_buffers(path: &Path) -> Result<Vec<Vec<u8>>, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let gltf::Gltf { document, blob } = gltf::Gltf::open(path).map_err(|e| err(&e))?;
    let buffers = gltf::import_buffers(&document, path.parent(), blob).map_err(|e| err(&e))?;
    Ok(buffers.into_iter().map(|b| b.0).collect())
}

/// The skeleton's joint names in TMDL joint order (glTF node names; what a
/// layer mask or `ik` names). Empty for a model without a skeleton or a
/// fake object. Tools only: the TMDL keeps no names.
pub fn joint_names(path: &Path, opts: &ModelOptions) -> Result<Vec<String>, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    if name.ends_with(".prim.ron") {
        return Ok(Vec::new());
    }
    Ok(load_gltf(path, opts)?.joint_names)
}

/// The skeleton's joints in TMDL joint order with their parents: what a
/// layer mask's `"x/*"` (a joint and its subtree) resolves against. Empty
/// for a model without a skeleton or a fake object.
pub fn joints(path: &Path, opts: &ModelOptions) -> Result<Vec<trino_scene::anim::Joint>, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    if name.ends_with(".prim.ron") {
        return Ok(Vec::new());
    }
    let data = load_gltf(path, opts)?;
    let Some(skel) = data.skeleton.as_ref() else {
        return Ok(Vec::new());
    };
    Ok(data
        .joint_names
        .iter()
        .enumerate()
        .map(|(j, n)| trino_scene::anim::Joint {
            name: n.clone(),
            parent: skel
                .joints
                .get(j)
                .map(|x| x.parent)
                .filter(|&p| p >= 0 && (p as usize) < j)
                .map(|p| p as usize),
        })
        .collect())
}

/// The skeleton's joints with their bind matrices (TMDL order): what a face
/// resolves its joint names and rest axes against (ADR 0117). No joints for
/// a model without a skeleton or a fake object.
pub fn face_model(
    path: &Path,
    opts: &ModelOptions,
) -> Result<trino_scene::face::FaceModel, String> {
    let mut out = trino_scene::face::FaceModel {
        joints: Vec::new(),
        mirror_x: opts.mirror_x,
    };
    if path.to_string_lossy().ends_with(".prim.ron") {
        return Ok(out);
    }
    let data = load_gltf(path, opts)?;
    let Some(skel) = data.skeleton.as_ref() else {
        return Ok(out);
    };
    out.joints = data
        .joint_names
        .iter()
        .zip(&skel.joints)
        .enumerate()
        .map(|(j, (name, joint))| trino_scene::face::FaceJoint {
            name: name.clone(),
            parent: (joint.parent >= 0 && (joint.parent as usize) < j)
                .then_some(joint.parent as usize),
            inverse_bind: joint.inverse_bind,
        })
        .collect();
    Ok(out)
}

/// Interpolation-aware sample of a keyframed channel at time `t`.
fn sample_channel<const N: usize>(
    times: &[f32],
    values: &[[f32; N]],
    interp: gltf::animation::Interpolation,
    t: f32,
    lerp: impl Fn([f32; N], [f32; N], f32) -> [f32; N],
) -> [f32; N] {
    use gltf::animation::Interpolation;
    // CUBICSPLINE stores (in-tangent, value, out-tangent) triplets: use the
    // values (the curve passes through them; tangents are dropped).
    let value = |k: usize| match interp {
        Interpolation::CubicSpline => values[k * 3 + 1],
        _ => values[k],
    };
    if times.is_empty() {
        return [0.0; N];
    }
    if t <= times[0] {
        return value(0);
    }
    let last = times.len() - 1;
    if t >= times[last] {
        return value(last);
    }
    let k = times.partition_point(|&x| x <= t).saturating_sub(1);
    let (t0, t1) = (times[k], times[k + 1]);
    match interp {
        Interpolation::Step => value(k),
        _ => {
            let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 0.0 };
            lerp(value(k), value(k + 1), f)
        }
    }
}

/// The primitive's color slots (custom attribute `_SLOT`, one scalar per
/// vertex, float or integer, 0..=4): zeros when it has none. Floats round
/// to the nearest slot (exporters write custom attributes as floats).
fn read_slots<'s>(
    primitive: &gltf::Primitive,
    buf: impl Clone + Fn(gltf::Buffer) -> Option<&'s [u8]>,
    count: usize,
) -> Result<Vec<u8>, String> {
    let Some(vals) = read_whole_numbers(primitive, "SLOT", "slot", buf, count)? else {
        return Ok(vec![0; count]);
    };
    vals.iter()
        .map(|&v| {
            let r = v.round();
            if (0.0..=MAX_SLOT as f64).contains(&r) {
                Ok(r as u8)
            } else {
                Err(format!("`_SLOT` value {v} is out of range 0..={MAX_SLOT}"))
            }
        })
        .collect()
}

/// A scalar custom attribute holding a whole number per vertex (`_SLOT`,
/// `_ENTRY`), as stored; `None` when the primitive has none.
fn read_whole_numbers<'s>(
    primitive: &gltf::Primitive,
    extra: &str,
    what: &str,
    buf: impl Clone + Fn(gltf::Buffer) -> Option<&'s [u8]>,
    count: usize,
) -> Result<Option<Vec<f64>>, String> {
    use gltf::accessor::{DataType, Dimensions, Iter};
    let Some(acc) = primitive.get(&gltf::Semantic::Extras(extra.into())) else {
        return Ok(None);
    };
    if acc.dimensions() != Dimensions::Scalar {
        return Err(format!(
            "`_{extra}` must be a SCALAR attribute (one {what} per vertex)"
        ));
    }
    if acc.count() != count {
        return Err(format!(
            "`_{extra}` has {} values for {count} vertices",
            acc.count()
        ));
    }
    fn ints<'s, T: gltf::accessor::Item + Copy + Into<f64>>(
        acc: gltf::Accessor,
        buf: impl Clone + Fn(gltf::Buffer) -> Option<&'s [u8]>,
    ) -> Option<Vec<f64>> {
        Some(Iter::<T>::new(acc, buf)?.map(Into::into).collect())
    }
    let vals = match acc.data_type() {
        DataType::F32 => ints::<f32>(acc, buf),
        DataType::U8 => ints::<u8>(acc, buf),
        DataType::I8 => ints::<i8>(acc, buf),
        DataType::U16 => ints::<u16>(acc, buf),
        DataType::I16 => ints::<i16>(acc, buf),
        DataType::U32 => ints::<u32>(acc, buf),
    }
    .ok_or_else(|| format!("`_{extra}` accessor has no readable data"))?;
    Ok(Some(vals))
}

/// A surface entry number as a byte; a vertex names one of 16.
fn entry_number(v: f64, from: &str) -> Result<u8, String> {
    let r = v.round();
    if (0.0..=15.0).contains(&r) {
        Ok(r as u8)
    } else {
        Err(format!("`{from}` entry {v} is out of range 0..=15"))
    }
}

/// `_SURF` as a four-component attribute: entry (a whole number), then
/// dirt, occlusion and the free value in 0..=1 (floats) or 0..=255 (bytes).
/// An attribute's entry that is a blend of two (a subdivided or decimated
/// mesh interpolates it), past what a float's rounding explains.
fn is_between(v: f64) -> bool {
    (v - v.round()).abs() > 0.01
}

fn read_surf_vector<'s>(
    primitive: &gltf::Primitive,
    buf: impl Clone + Fn(gltf::Buffer) -> Option<&'s [u8]>,
    count: usize,
    between: &mut usize,
) -> Result<Option<Vec<[u8; 4]>>, String> {
    use gltf::accessor::{DataType, Dimensions, Iter};
    let Some(acc) = primitive.get(&gltf::Semantic::Extras("SURF".into())) else {
        return Ok(None);
    };
    if acc.dimensions() != Dimensions::Vec4 || acc.count() != count {
        return Err(format!(
            "`_SURF` must be a VEC4 attribute (entry, dirt, occlusion, free) of {count} vertices"
        ));
    }
    let unit = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let out: Option<Vec<Result<[u8; 4], String>>> = match acc.data_type() {
        DataType::F32 => Iter::<[f32; 4]>::new(acc, buf).map(|it| {
            it.map(|[e, d, o, w]| {
                *between += usize::from(is_between(e as f64));
                Ok([entry_number(e as f64, "_SURF")?, unit(d), unit(o), unit(w)])
            })
            .collect()
        }),
        DataType::U8 => Iter::<[u8; 4]>::new(acc, buf).map(|it| {
            it.map(|[e, d, o, w]| Ok([entry_number(e as f64, "_SURF")?, d, o, w]))
                .collect()
        }),
        _ => return Err("`_SURF` holds floats or bytes".into()),
    };
    let out = out.ok_or("`_SURF` accessor has no readable data")?;
    out.into_iter().collect::<Result<_, _>>().map(Some)
}

/// A primitive's surface values: `_ENTRY` with `_DIRT`, `_OCCL` and `_WET`,
/// else `_SURF`, else `COLOR_1` (`color1`, red occlusion, green entry in 16
/// steps of 16, blue dirt), else entry 0.
fn read_surf<'s>(
    primitive: &gltf::Primitive,
    buf: impl Clone + Fn(gltf::Buffer) -> Option<&'s [u8]>,
    color1: Option<Vec<[u8; 4]>>,
    count: usize,
    facts: &mut SurfFacts,
) -> Result<Vec<[u8; 4]>, String> {
    if let Some(entries) = read_whole_numbers(primitive, "ENTRY", "entry", buf.clone(), count)? {
        let dirt = read_toon_scalar(primitive, "DIRT", 0, buf.clone(), count)?;
        let occlusion = read_toon_scalar(primitive, "OCCL", 255, buf.clone(), count)?;
        let free = read_toon_scalar(primitive, "WET", 0, buf, count)?;
        facts.attributes += count;
        facts.between += entries.iter().filter(|&&e| is_between(e)).count();
        return entries
            .iter()
            .enumerate()
            .map(|(i, &e)| Ok([entry_number(e, "_ENTRY")?, dirt[i], occlusion[i], free[i]]))
            .collect();
    }
    if let Some(surf) = read_surf_vector(primitive, buf, count, &mut facts.between)? {
        facts.attributes += count;
        return Ok(surf);
    }
    if let Some(colors) = color1 {
        if colors.len() != count {
            return Err(format!(
                "`COLOR_1` has {} values for {count} vertices",
                colors.len()
            ));
        }
        facts.color1 += count;
        return Ok(colors
            .into_iter()
            .map(|[r, g, b, _]| {
                let entry = ((g as u16 + 8) >> 4).min(15) as u8;
                // One step of a byte is rounding, not a blend.
                if g.abs_diff(entry * 16) > 1 {
                    facts.fractions += 1;
                }
                [entry, b, r, 0]
            })
            .collect());
    }
    facts.none += count;
    Ok(vec![[0, 0, 255, 0]; count])
}

/// Read a per-vertex `0..=1` float or `0..=255` byte scalar custom attribute
/// (`_RAMP` or `_LINE`, where the `gltf` crate drops the leading underscore:
/// `Semantic::Extras("RAMP")`). Returns `default` for every vertex when absent.
fn read_toon_scalar<'s>(
    primitive: &gltf::Primitive,
    extra: &str,
    default: u8,
    buf: impl Clone + Fn(gltf::Buffer) -> Option<&'s [u8]>,
    count: usize,
) -> Result<Vec<u8>, String> {
    use gltf::accessor::{DataType, Dimensions, Iter};
    let Some(acc) = primitive.get(&gltf::Semantic::Extras(extra.into())) else {
        return Ok(vec![default; count]);
    };
    if acc.dimensions() != Dimensions::Scalar {
        return Err(format!("`_{extra}` must be a SCALAR attribute"));
    }
    if acc.count() != count {
        return Err(format!(
            "`_{extra}` has {} values for {count} vertices",
            acc.count()
        ));
    }
    let normalized = acc.normalized();
    let out: Option<Vec<u8>> = match acc.data_type() {
        DataType::F32 => {
            Iter::<f32>::new(acc, buf).map(|it| it.map(trino_core::Ramp::byte_from_unit).collect())
        }
        DataType::U8 => Iter::<u8>::new(acc, buf).map(|it| it.collect()),
        DataType::U16 => Iter::<u16>::new(acc, buf).map(|it| {
            it.map(|v| {
                if normalized {
                    ((v as f32 / 65535.0) * 255.0 + 0.5) as u8
                } else {
                    v.min(255) as u8
                }
            })
            .collect()
        }),
        DataType::I8 => Iter::<i8>::new(acc, buf).map(|it| it.map(|v| v.max(0) as u8).collect()),
        DataType::I16 => {
            Iter::<i16>::new(acc, buf).map(|it| it.map(|v| v.clamp(0, 255) as u8).collect())
        }
        DataType::U32 => {
            Iter::<u32>::new(acc, buf).map(|it| it.map(|v| v.min(255) as u8).collect())
        }
    };
    out.ok_or_else(|| format!("`_{extra}` accessor has no readable data"))
}

/// Read an optional per-vertex float scalar custom attribute (`_LOD`,
/// issue #376) for bake-time LOD simplification priority. Returns `None`
/// when absent.
fn read_lod_priority<'s>(
    primitive: &gltf::Primitive,
    buf: impl Clone + Fn(gltf::Buffer) -> Option<&'s [u8]>,
    count: usize,
) -> Result<Option<Vec<f32>>, String> {
    use gltf::accessor::{DataType, Dimensions, Iter};
    let Some(acc) = primitive.get(&gltf::Semantic::Extras("LOD".into())) else {
        return Ok(None);
    };
    if acc.dimensions() != Dimensions::Scalar {
        return Err("`_LOD` must be a SCALAR attribute".into());
    }
    if acc.count() != count {
        return Err(format!(
            "`_LOD` has {} values for {count} vertices",
            acc.count()
        ));
    }
    let normalized = acc.normalized();
    let out: Option<Vec<f32>> = match acc.data_type() {
        DataType::F32 => Iter::<f32>::new(acc, buf).map(|it| it.collect()),
        DataType::U8 => Iter::<u8>::new(acc, buf).map(|it| {
            it.map(|v| {
                if normalized {
                    v as f32 / 255.0
                } else {
                    v as f32
                }
            })
            .collect()
        }),
        DataType::U16 => Iter::<u16>::new(acc, buf).map(|it| {
            it.map(|v| {
                if normalized {
                    v as f32 / 65535.0
                } else {
                    v as f32
                }
            })
            .collect()
        }),
        DataType::I8 => Iter::<i8>::new(acc, buf).map(|it| {
            it.map(|v| {
                if normalized {
                    (v as f32 / 127.0).max(-1.0)
                } else {
                    v as f32
                }
            })
            .collect()
        }),
        DataType::I16 => Iter::<i16>::new(acc, buf).map(|it| {
            it.map(|v| {
                if normalized {
                    (v as f32 / 32767.0).max(-1.0)
                } else {
                    v as f32
                }
            })
            .collect()
        }),
        DataType::U32 => Iter::<u32>::new(acc, buf).map(|it| it.map(|v| v as f32).collect()),
    };
    out.ok_or_else(|| "`_LOD` accessor has no readable data".to_string())
        .map(Some)
}

fn node_trs(node: &gltf::Node) -> Trs {
    let (t, r, s) = node.transform().decomposed();
    Trs { t, r, s }
}

/// Regroup the merged index array by glTF material (issue #177): each
/// material's primitives become one contiguous range, the ranges in
/// ascending material order (the default material last), so a model's
/// submesh order does not depend on how the exporter ordered its nodes. The
/// vertices stay as the primitives wrote them. With fewer than two
/// materials nothing is split (the model bakes as before), and a lone
/// material's texture becomes the model's. `prims` is one
/// `(material, name, texture, first index, end index)` per primitive.
type PrimSpanTuple = (Option<usize>, Option<String>, Option<u32>, usize, usize);

fn group_submeshes(data: &mut MeshData, prims: &[PrimSpanTuple]) -> Result<(), String> {
    use trino_core::render3d::NO_MATERIAL;
    let key = |m: Option<usize>| m.map_or(NO_MATERIAL, |i| i as u32);
    let mut materials: Vec<u32> = prims.iter().map(|p| key(p.0)).collect();
    materials.sort_unstable();
    materials.dedup();
    if materials.len() < 2 {
        // One material: no split. Its own texture is the model's.
        if let Some(t) = prims.first().and_then(|p| p.2) {
            data.texture = Some(t);
        }
        return Ok(());
    }
    let old = std::mem::take(&mut data.indices);
    for m in materials {
        let first = data.indices.len();
        let mut name = None;
        let mut texture = None;
        for p in prims.iter().filter(|p| key(p.0) == m) {
            data.indices.extend_from_slice(&old[p.3..p.4]);
            name = name.or_else(|| p.1.clone());
            texture = texture.or(p.2);
        }
        let count = data.indices.len() - first;
        if !count.is_multiple_of(3) {
            return Err("a material's primitives are not whole triangles".into());
        }
        if count == 0 {
            continue;
        }
        data.submeshes.push(SubmeshData {
            first_index: first as u32,
            index_count: count as u32,
            texture,
            material: m,
            name,
        });
    }
    Ok(())
}

fn load_gltf(path: &Path, opts: &ModelOptions) -> Result<MeshData, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let (doc, buffers, images) = gltf::import(path).map_err(|e| err(&e))?;
    let buf = |b: gltf::Buffer| buffers.get(b.index()).map(|d| &d.0[..]);

    // Scene graph: parents, world rest transforms, preorder (parents first).
    let scene = doc.default_scene().or_else(|| doc.scenes().next());
    let node_count = doc.nodes().count();
    let mut parent: Vec<Option<usize>> = vec![None; node_count];
    let mut world: Vec<Mat4> = vec![IDENTITY; node_count];
    let mut preorder: Vec<usize> = Vec::new();
    if let Some(scene) = &scene {
        let mut work: Vec<(gltf::Node, Option<usize>, Mat4)> =
            scene.nodes().map(|n| (n, None, IDENTITY)).collect();
        work.reverse();
        while let Some((node, par, parent_world)) = work.pop() {
            let i = node.index();
            parent[i] = par;
            world[i] = mat_mul(parent_world, node.transform().matrix());
            preorder.push(i);
            let mut kids: Vec<_> = node.children().map(|c| (c, Some(i), world[i])).collect();
            kids.reverse();
            work.extend(kids);
        }
    }

    // Skeleton source: a skin (first one used by a mesh node) or, for
    // animated files without skins, every scene node as a rigid joint.
    let animated = doc.animations().next().is_some();
    let skin = preorder
        .iter()
        .filter_map(|&i| doc.nodes().nth(i).and_then(|n| n.skin()))
        .next();
    let mut joint_nodes: Vec<usize> = Vec::new();
    if let Some(skin) = &skin {
        let in_skin: std::collections::HashSet<usize> = skin.joints().map(|j| j.index()).collect();
        joint_nodes = preorder
            .iter()
            .copied()
            .filter(|i| in_skin.contains(i))
            .collect();
    } else if animated {
        joint_nodes = preorder.clone();
    }
    let rigged = !joint_nodes.is_empty();
    if let Some(why) = opts.budget.check_joints(joint_nodes.len()) {
        return Err(err(&why));
    }
    let joint_of_node: std::collections::HashMap<usize, usize> = joint_nodes
        .iter()
        .enumerate()
        .map(|(j, &n)| (n, j))
        .collect();
    let nearest_joint = |mut n: usize| -> Option<usize> {
        loop {
            if let Some(&j) = joint_of_node.get(&n) {
                return Some(j);
            }
            n = parent[n]?;
        }
    };
    // Static product of non-joint nodes between a joint and its nearest
    // joint ancestor (the whole ancestor chain for roots).
    let pre: Vec<Mat4> = joint_nodes
        .iter()
        .map(|&n| {
            let mut m = IDENTITY;
            let mut p = parent[n];
            while let Some(a) = p {
                if joint_of_node.contains_key(&a) {
                    break;
                }
                m = mat_mul(doc.nodes().nth(a).unwrap().transform().matrix(), m);
                p = parent[a];
            }
            m
        })
        .collect();
    let local = |j: usize, trs: &Trs| Trs::from_matrix(&mat_mul(pre[j], trs.matrix()));

    let mut data = MeshData::default();
    // Per primitive: its material (index, name), its texture and its span of
    // `data.indices` — what `submeshes` groups by material.
    struct PrimSpan {
        material: Option<usize>,
        name: Option<String>,
        texture: Option<u32>,
        first: usize,
        end: usize,
    }
    let mut spans: Vec<PrimSpan> = Vec::new();
    let mut joint_of_vertex: Vec<u8> = Vec::new();
    // (second joint, weight) per vertex — only kept with `opts.smooth`.
    let mut blend_of_vertex: Vec<[u8; 2]> = Vec::new();
    // Four weights (`skinning = "smooth4"` on a platform that takes them):
    // the three extra joints and their weight bytes per vertex.
    let mut wide_of_vertex: Vec<[u8; 6]> = Vec::new();
    let four = opts.weights >= MAX_SKIN_WEIGHTS && opts.budget.max_weights >= MAX_SKIN_WEIGHTS;
    // A static joint for unskinned meshes outside the rig (skinned files).
    let mut needs_static_joint = false;
    let static_joint = joint_nodes.len();

    let mesh_nodes: Vec<usize> = if preorder.is_empty() {
        Vec::new()
    } else {
        preorder
            .iter()
            .copied()
            .filter(|&i| doc.nodes().nth(i).unwrap().mesh().is_some())
            .collect()
    };
    let mut instanced: Vec<(gltf::Mesh, Option<usize>)> = mesh_nodes
        .iter()
        .map(|&i| (doc.nodes().nth(i).unwrap().mesh().unwrap(), Some(i)))
        .collect();
    if instanced.is_empty() {
        instanced = doc.meshes().map(|m| (m, None)).collect();
    }
    if instanced.is_empty() {
        return Err(err(&"glTF contains no mesh"));
    }

    for (mesh, node_index) in &instanced {
        let node = node_index.and_then(|i| doc.nodes().nth(i));
        let skinned = rigged && skin.is_some() && node.as_ref().is_some_and(|n| n.skin().is_some());
        let xform = match node_index {
            Some(i) if !skinned => world[*i],
            _ => IDENTITY, // skinned vertices are already in bind space
        };
        let owner = node_index.and_then(nearest_joint);
        for primitive in mesh.primitives() {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                continue; // engine rasterizes triangles only
            }
            let reader = primitive.reader(buf);
            let prim_pos: Vec<[f32; 3]> = match reader.read_positions() {
                Some(p) => p.collect(),
                None => continue,
            };
            let prim_nrm: Vec<[f32; 3]> = reader
                .read_normals()
                .ok_or_else(|| err(&"primitive has no NORMAL (export with normals)"))?
                .collect();
            if prim_nrm.len() != prim_pos.len() {
                return Err(err(&"attribute counts do not match POSITION count"));
            }

            // Vertex colors: COLOR_0 > baseColorTexture@UV > baseColorFactor.
            let pbr = primitive.material().pbr_metallic_roughness();
            let factor = pbr.base_color_factor();
            let fmul = |c: [u8; 4]| {
                [
                    (c[0] as f32 * factor[0]) as u8,
                    (c[1] as f32 * factor[1]) as u8,
                    (c[2] as f32 * factor[2]) as u8,
                    (c[3] as f32 * factor[3]) as u8,
                ]
            };
            // Textured models keep UVs and sample at runtime; the vertex
            // color is then COLOR_0 or the factor (the texture modulates it).
            // A material with its own texture (`submeshes`) is textured too.
            let material_name = primitive.material().name().map(String::from);
            let material_texture =
                opts.material_texture(material_name.as_deref(), primitive.material().index());
            let textured = opts.texture.is_some() || material_texture.is_some();
            let tex_set = pbr.base_color_texture().map_or(0, |i| i.tex_coord());
            let prim_uv: Vec<[f32; 2]> = reader
                .read_tex_coords(tex_set)
                .map(|t| t.into_f32().collect())
                .unwrap_or_default();
            let prim_col: Vec<[u8; 4]> = if let Some(c) = reader.read_colors(0) {
                c.into_rgba_f32().map(color0_to_display).collect()
            } else if textured {
                vec![fmul([255, 255, 255, 255]); prim_pos.len()]
            } else {
                let tex = pbr.base_color_texture().and_then(|info| {
                    let image = images.get(info.texture().source().index())?;
                    let uvs: Vec<[f32; 2]> = reader
                        .read_tex_coords(info.tex_coord())?
                        .into_f32()
                        .collect();
                    Some((image, uvs))
                });
                match tex {
                    Some((image, uvs)) if uvs.len() == prim_pos.len() => uvs
                        .iter()
                        .map(|uv| {
                            fmul(sample_image(image, uv[0], uv[1]).unwrap_or([255, 255, 255, 255]))
                        })
                        .collect(),
                    _ => vec![fmul([255, 255, 255, 255]); prim_pos.len()],
                }
            };
            if prim_col.len() != prim_pos.len() {
                return Err(err(&"attribute counts do not match POSITION count"));
            }
            let prim_slots = read_slots(&primitive, buf, prim_pos.len()).map_err(|e| err(&e))?;
            let prim_ramp = read_toon_scalar(&primitive, "RAMP", 128, buf, prim_pos.len())
                .map_err(|e| err(&e))?;
            let prim_line = read_toon_scalar(&primitive, "LINE", 255, buf, prim_pos.len())
                .map_err(|e| err(&e))?;
            if let Some(palette) = &opts.palette {
                if reader.read_tex_coords(0).is_none() {
                    return Err(err(&format!(
                        "mesh `{}` has no TEXCOORD_0: a palette model's surfaces are sampled by its UVs (unwrap it, and export UVs)",
                        mesh.name().unwrap_or("unnamed")
                    )));
                }
                let color1: Option<Vec<[u8; 4]>> = reader
                    .read_colors(1)
                    .filter(|_| palette.color1)
                    .map(|c| c.into_rgba_u8().collect());
                let surf = read_surf(
                    &primitive,
                    buf,
                    color1,
                    prim_pos.len(),
                    &mut data.surf_facts,
                )
                .map_err(|e| err(&e))?;
                data.surf.extend(surf);
            }
            // (A part without the mask, beside one that has it, shakes fully.)
            let prim_leaf = (primitive.get(&gltf::Semantic::Extras("FLUTTER".into())))
                .map(|_| read_toon_scalar(&primitive, "FLUTTER", 255, buf, prim_pos.len()))
                .transpose()
                .map_err(|e| err(&e))?;
            let prim_lod =
                read_lod_priority(&primitive, buf, prim_pos.len()).map_err(|e| err(&e))?;

            // Joint per vertex.
            if rigged {
                if skinned {
                    let skin = skin.as_ref().unwrap();
                    let skin_nodes: Vec<usize> = skin.joints().map(|j| j.index()).collect();
                    let js: Vec<[u16; 4]> = reader
                        .read_joints(0)
                        .ok_or_else(|| err(&"skinned primitive has no JOINTS_0"))?
                        .into_u16()
                        .collect();
                    let ws: Vec<[f32; 4]> = reader
                        .read_weights(0)
                        .ok_or_else(|| err(&"skinned primitive has no WEIGHTS_0"))?
                        .into_f32()
                        .collect();
                    for (j4, w4) in js.iter().zip(ws.iter()) {
                        // Rigid binding: the heaviest influence wins.
                        let mut order = [0usize, 1, 2, 3];
                        order.sort_by(|&a, &b| w4[b].total_cmp(&w4[a]));
                        let k = order[0];
                        let node = skin_nodes
                            .get(j4[k] as usize)
                            .ok_or_else(|| err(&"JOINTS_0 index out of range"))?;
                        joint_of_vertex.push(joint_of_node[node] as u8);
                        // Smooth skinning (opt-in): keep the runner-up too,
                        // renormalized over the two.
                        if opts.smooth && four {
                            // The three runners-up, renormalized over the
                            // influences kept (a zero weight is unused).
                            let total: f32 = w4.iter().sum();
                            let mut rec = [0u8; 6];
                            if total > 0.0 {
                                for (slot, &o) in order[1..].iter().enumerate() {
                                    if w4[o] <= 0.0 {
                                        continue;
                                    }
                                    let node2 = skin_nodes
                                        .get(j4[o] as usize)
                                        .ok_or_else(|| err(&"JOINTS_0 index out of range"))?;
                                    rec[slot] = joint_of_node[node2] as u8;
                                    rec[3 + slot] = (w4[o] / total * 255.0).round() as u8;
                                }
                            }
                            wide_of_vertex.push(rec);
                        }
                        let k2 = order[1];
                        let (w1, w2) = (w4[k], w4[k2]);
                        let blend = if opts.smooth && !four && w2 > 0.0 && w1 + w2 > 0.0 {
                            let node2 = skin_nodes
                                .get(j4[k2] as usize)
                                .ok_or_else(|| err(&"JOINTS_0 index out of range"))?;
                            let w = (w2 / (w1 + w2) * 255.0).round() as u8;
                            [joint_of_node[node2] as u8, w]
                        } else {
                            [0, 0]
                        };
                        blend_of_vertex.push(blend);
                    }
                } else {
                    let j = match owner {
                        Some(j) => j,
                        None => {
                            needs_static_joint = true;
                            static_joint
                        }
                    };
                    joint_of_vertex.extend(std::iter::repeat_n(j as u8, prim_pos.len()));
                    blend_of_vertex.extend(std::iter::repeat_n([0u8, 0], prim_pos.len()));
                    if opts.smooth && four {
                        wide_of_vertex.extend(std::iter::repeat_n([0u8; 6], prim_pos.len()));
                    }
                }
            }

            let base = data.positions.len() as u32;
            data.positions
                .extend(prim_pos.iter().map(|p| mat_point(&xform, *p)));
            data.normals
                .extend(prim_nrm.iter().map(|n| mat_dir(&xform, *n)));
            data.colors.extend(prim_col);
            data.slots.extend(prim_slots);
            if prim_leaf.is_some() || !data.flutter.is_empty() {
                data.flutter.resize(base as usize, 254);
                let leaf =
                    prim_leaf.unwrap_or_else(|| vec![254; data.positions.len() - base as usize]);
                data.flutter.extend(leaf.into_iter().map(|f| f.min(254)));
            }
            data.toon_attrs
                .extend(prim_ramp.into_iter().zip(prim_line).map(|(r, l)| [r, l]));
            if let Some(lod_p) = prim_lod {
                if data.lod_priority.len() < base as usize {
                    data.lod_priority.resize(base as usize, 0.0);
                }
                data.lod_priority.extend(lod_p);
            } else if !data.lod_priority.is_empty() {
                data.lod_priority
                    .extend(std::iter::repeat_n(0.0, prim_pos.len()));
            }
            if prim_uv.len() == prim_pos.len() {
                data.uvs.extend(prim_uv);
            } else {
                data.uvs
                    .extend(std::iter::repeat_n([0.0, 0.0], prim_pos.len()));
            }
            let first = data.indices.len();
            match reader.read_indices() {
                Some(idx) => data.indices.extend(idx.into_u32().map(|i| base + i)),
                None => data.indices.extend(base..data.positions.len() as u32),
            }
            spans.push(PrimSpan {
                material: primitive.material().index(),
                name: material_name,
                texture: material_texture.map(trino_core::asset_id),
                first,
                end: data.indices.len(),
            });
        }
    }
    if opts.submeshes {
        group_submeshes(
            &mut data,
            &spans
                .iter()
                .map(|p| (p.material, p.name.clone(), p.texture, p.first, p.end))
                .collect::<Vec<_>>(),
        )
        .map_err(|e| err(&e))?;
    }

    // Markers: the scene's named empties (issue #180). A node with no mesh,
    // camera, or mesh below it; with a skin, also not a joint and with no
    // joint below it (the exporter's armature object holds the bones). Each
    // follows its nearest joint ancestor (a node-animated file's own joint
    // for an empty that is one), at the matrix it has there at the rest pose.
    data.markers = {
        let nodes: Vec<gltf::Node> = doc.nodes().collect();
        let mut has_mesh = vec![false; node_count];
        let mut has_joint = vec![false; node_count];
        for &i in preorder.iter().rev() {
            has_mesh[i] |= nodes[i].mesh().is_some();
            has_joint[i] |= joint_of_node.contains_key(&i);
            if let Some(p) = parent[i] {
                (has_mesh[p], has_joint[p]) =
                    (has_mesh[p] | has_mesh[i], has_joint[p] | has_joint[i]);
            }
        }
        preorder
            .iter()
            .copied()
            .filter(|&i| {
                nodes[i].name().is_some()
                    && nodes[i].camera().is_none()
                    && !has_mesh[i]
                    && (skin.is_none() || !has_joint[i])
            })
            .map(|i| {
                let (joint, local) = match joint_of_node.get(&i) {
                    // A node-animated file: the empty is a joint itself.
                    Some(&j) => (Some(j), IDENTITY),
                    None => match parent[i].and_then(nearest_joint) {
                        Some(j) => (
                            Some(j),
                            mat_mul(affine_inverse(&world[joint_nodes[j]]), world[i]),
                        ),
                        None => (None, world[i]),
                    },
                };
                MarkerData {
                    name: nodes[i].name().unwrap_or_default().to_string(),
                    joint: joint.map(|j| j as u8),
                    local: std::array::from_fn(|r| std::array::from_fn(|c| local[c][r])),
                }
            })
            .collect()
    };

    if !rigged {
        if opts.mirror_x {
            data.mirror_x();
        }
        return Ok(data);
    }

    // Joints: parent, inverse bind, rest pose.
    let ibms: Option<Vec<Mat4>> = skin.as_ref().map(|s| {
        let reader = s.reader(buf);
        let nodes: Vec<usize> = s.joints().map(|j| j.index()).collect();
        let mats: Vec<Mat4> = reader
            .read_inverse_bind_matrices()
            .map(|m| m.collect())
            .unwrap_or_else(|| vec![IDENTITY; nodes.len()]);
        // Reorder from skin order to our preorder.
        joint_nodes
            .iter()
            .map(|n| {
                let k = nodes.iter().position(|x| x == n).unwrap();
                mats.get(k).copied().unwrap_or(IDENTITY)
            })
            .collect()
    });
    let to_rows =
        |m: &Mat4| -> [[f32; 4]; 3] { std::array::from_fn(|r| std::array::from_fn(|c| m[c][r])) };
    let mut joints: Vec<JointData> = joint_nodes
        .iter()
        .enumerate()
        .map(|(j, &n)| {
            let parent_joint = parent[n].and_then(nearest_joint).map_or(-1, |p| p as i32);
            let ibm = match &ibms {
                Some(m) => m[j],
                None => affine_inverse(&world[n]),
            };
            JointData {
                parent: parent_joint,
                inverse_bind: to_rows(&ibm),
                rest: local(j, &node_trs(&doc.nodes().nth(n).unwrap())),
            }
        })
        .collect();
    if needs_static_joint {
        joints.push(JointData {
            parent: -1,
            inverse_bind: to_rows(&IDENTITY),
            rest: Trs::IDENTITY,
        });
    }
    if let Some(why) = opts.budget.check_joints(joints.len()) {
        return Err(err(&why));
    }

    // Clips: sample every channel at the fixed rate.
    let fps = opts.anim_fps.max(1.0);
    let mut clips = Vec::new();
    for (ai, anim) in doc.animations().enumerate() {
        let name = anim
            .name()
            .map(String::from)
            .unwrap_or_else(|| format!("anim{ai}"));
        // Per joint: (times, values) for t / r / s.
        type Track<const N: usize> =
            Option<(Vec<f32>, Vec<[f32; N]>, gltf::animation::Interpolation)>;
        let mut tracks: Vec<(Track<3>, Track<4>, Track<3>)> =
            vec![(None, None, None); joint_nodes.len()];
        // Clips start at their first keyframe: exporters offset the
        // timeline (Blender's starts at frame 1 = 1/24 s), and sampling from
        // t = 0 put a held duplicate of the first pose into every loop — a
        // visible hitch at the seam.
        let mut start = f32::MAX;
        let mut end = 0.0f32;
        for channel in anim.channels() {
            let Some(&j) = joint_of_node.get(&channel.target().node().index()) else {
                continue; // animates a node outside the rig
            };
            let reader = channel.reader(buf);
            let Some(times) = reader.read_inputs().map(|i| i.collect::<Vec<f32>>()) else {
                continue;
            };
            start = start.min(times.first().copied().unwrap_or(0.0));
            end = end.max(times.last().copied().unwrap_or(0.0));
            let interp = channel.sampler().interpolation();
            use gltf::animation::util::ReadOutputs;
            match reader.read_outputs() {
                Some(ReadOutputs::Translations(v)) => {
                    tracks[j].0 = Some((times, v.collect(), interp))
                }
                Some(ReadOutputs::Rotations(v)) => {
                    tracks[j].1 = Some((times, v.into_f32().collect(), interp))
                }
                Some(ReadOutputs::Scales(v)) => tracks[j].2 = Some((times, v.collect(), interp)),
                _ => {} // morph weights: not supported (rigid skeleton only)
            }
        }
        if start > end {
            start = 0.0; // no channel targets the rig
        }
        let duration = end - start;
        let frame_count = ((duration * fps).round() as usize).max(1) + 1;
        let lerp3 =
            |a: [f32; 3], b: [f32; 3], t: f32| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
        let mut frames = Vec::with_capacity(frame_count);
        for f in 0..frame_count {
            let t = start + (f as f32 / fps).min(duration);
            let mut frame: Vec<Trs> = joint_nodes
                .iter()
                .enumerate()
                .map(|(j, &n)| {
                    let rest = node_trs(&doc.nodes().nth(n).unwrap());
                    let (tt, rt, st) = &tracks[j];
                    let trs = Trs {
                        t: tt
                            .as_ref()
                            .map_or(rest.t, |(ts, vs, i)| sample_channel(ts, vs, *i, t, lerp3)),
                        r: rt.as_ref().map_or(rest.r, |(ts, vs, i)| {
                            normalize_quat(sample_channel(ts, vs, *i, t, nlerp))
                        }),
                        s: st
                            .as_ref()
                            .map_or(rest.s, |(ts, vs, i)| sample_channel(ts, vs, *i, t, lerp3)),
                    };
                    local(j, &trs)
                })
                .collect();
            if needs_static_joint {
                frame.push(Trs::IDENTITY);
            }
            frames.push(frame);
        }
        let looping = !opts.once.iter().any(|o| o == &name);
        clips.push(ClipData {
            name,
            fps,
            looping,
            frames,
            ..ClipData::default()
        });
    }

    if opts.smooth && four {
        if needs_static_joint {
            wide_of_vertex.resize(joint_of_vertex.len(), [0; 6]);
        }
        data.wide = wide_of_vertex;
    } else if opts.smooth {
        if needs_static_joint {
            // Unskinned meshes in a skinned file: no blend for those.
            blend_of_vertex.resize(joint_of_vertex.len(), [0, 0]);
        }
        data.blend = blend_of_vertex;
    }
    data.budget = Some(opts.budget.clone());
    data.joint_nodes = joint_nodes
        .iter()
        .zip(&pre)
        .map(|(&node, &between)| JointNode { node, between })
        .collect();
    data.joint_names = joint_nodes
        .iter()
        .map(|&n| {
            doc.nodes()
                .nth(n)
                .and_then(|x| x.name().map(String::from))
                .unwrap_or_default()
        })
        .collect();
    data.skeleton = Some(SkeletonData {
        joint_of_vertex,
        joints,
        clips,
    });
    if opts.mirror_x {
        data.mirror_x();
    }
    Ok(data)
}

/// Bake the scene `decl.file` (relative to the project root, the parent of
/// `assets_root`) into a `TSCN` blob, resolving prefabs, materials and
/// `Auto` colliders exactly like the editor and `scene export`.
pub fn bake_scene(assets_root: &Path, file: &str) -> Result<Vec<u8>, String> {
    bake_scene_for(assets_root, file, crate::Platform::Pc)
}

/// [`bake_scene`] for one platform or hardware tier: each entity's variant
/// for `target` (`platforms` in the scene; `n64_expanded` falls back to
/// `n64`) is applied. Colliders always come from the PC models, so gameplay
/// is the same on every target.
pub fn bake_scene_for(
    assets_root: &Path,
    file: &str,
    target: impl Into<trino_scene::Target>,
) -> Result<Vec<u8>, String> {
    let target = target.into();
    let facts = platform_model_facts(assets_root, crate::Platform::of(target));
    bake_scene_with_facts(assets_root, file, facts, target)
}

/// [`bake_scene`] with what the caller already knows of the models (the bake
/// loop collects it while baking them — no second model bake).
pub fn bake_scene_with_facts(
    assets_root: &Path,
    file: &str,
    facts: ModelFacts,
    target: impl Into<trino_scene::Target>,
) -> Result<Vec<u8>, String> {
    let project = assets_root.parent().unwrap_or(Path::new(""));
    let scene = trino_scene::Scene::load(&project.join(file))?;
    let lib = scene_library(assets_root, file, facts)?;
    let (blob, warnings) = trino_scene::bake::to_tscn_for(&scene, &lib, target.into());
    if let Some(w) = warnings.first() {
        return Err(format!("scene `{file}`: {w}"));
    }
    Ok(blob)
}

/// The prefabs and materials a bake resolves the scene `file` against, with
/// the models' facts.
pub(crate) fn scene_library(
    assets_root: &Path,
    file: &str,
    facts: ModelFacts,
) -> Result<trino_scene::Library, String> {
    let project = assets_root.parent().unwrap_or(Path::new(""));
    let mut lib = trino_scene::Library::load(project);
    if let Some(e) = lib.errors.first() {
        return Err(format!("scene `{file}`: library error: {e}"));
    }
    facts.fill(&mut lib);
    // (A bake loop's facts carry none.)
    if lib.collision.is_empty() {
        lib.collision = crate::collision::ground_meshes(assets_root);
    }
    lib.impostors = crate::impostor::baked(assets_root);
    Ok(lib)
}

/// [`bake_scene_for`] as a console bake does it (issue #64): with
/// `bake_grading` on the scene's manifest entry, its environment's colors
/// graded through the LUT its `post.grading` names. `facts` are the image's
/// ([`crate::console_models`], or [`platform_model_facts`]): one for all its
/// scenes, since making them bakes every model.
pub fn bake_console_scene(
    assets_root: &Path,
    manifest: &crate::Manifest,
    decl: &crate::manifest::BlobDecl,
    platform: crate::Platform,
    target: impl Into<trino_scene::Target>,
    facts: &ModelFacts,
) -> Result<Vec<u8>, String> {
    let Some(lut) = scene_grading(assets_root, manifest, decl, platform)? else {
        return bake_scene_with_facts(assets_root, &decl.file, facts.clone(), target);
    };
    let lut = trino_core::Lut::parse(&lut).map_err(|e| format!("{}: {e:?}", decl.file))?;
    let project = assets_root.parent().unwrap_or(Path::new(""));
    let mut scene = trino_scene::Scene::load(&project.join(&decl.file))?;
    scene.environment = scene.environment.graded(&lut);
    let lib = scene_library(assets_root, &decl.file, facts.clone())?;
    let (blob, warnings) = trino_scene::bake::to_tscn_for(&scene, &lib, target.into());
    let file = &decl.file;
    if let Some(w) = warnings.first() {
        return Err(format!("scene `{file}`: {w}"));
    }
    Ok(blob)
}

/// The LUT a console bake grades scene `decl` through: `bake_grading` on,
/// a console, and the scene's `post.grading` (an error when it names
/// none).
pub fn scene_grading(
    assets_root: &Path,
    manifest: &crate::Manifest,
    decl: &crate::manifest::BlobDecl,
    platform: crate::Platform,
) -> Result<Option<Vec<u8>>, String> {
    if !decl.bake_grading || !matches!(platform, crate::Platform::N64 | crate::Platform::N3ds) {
        return Ok(None);
    }
    let project = assets_root.parent().unwrap_or(Path::new(""));
    let scene = trino_scene::Scene::load(&project.join(&decl.file))?;
    let grading = scene
        .environment
        .post
        .as_ref()
        .and_then(|p| p.grading.clone())
        .ok_or_else(|| {
            format!(
                "scene `{}`: bake_grading needs `environment.post.grading` (a `luts/<name>`)",
                decl.file
            )
        })?;
    manifest.lut_blob(assets_root, platform, &grading).map(Some)
}

/// The submeshes of a baked TMDL blob (0: it is drawn as one batch).
pub(crate) fn tmdl_submeshes(blob: &[u8]) -> usize {
    trino_core::render3d::Mesh::from_tmdl(blob).map_or(0, |mesh| mesh.submesh_count())
}

/// Bind-pose AABB of a baked TMDL blob.
pub fn tmdl_bounds(blob: &[u8]) -> Option<([f32; 3], [f32; 3])> {
    let (min, max) = trino_core::render3d::Mesh::from_tmdl(blob).ok()?.aabb()?;
    Some(([min.x, min.y, min.z], [max.x, max.y, max.z]))
}

/// Bind-pose bounding box `(min, max)` of every model in
/// `<assets_root>/manifest.toml`, keyed by logical path (`models/<name>`)
/// — what `Auto` scene colliders use. Models that fail to bake are skipped
/// (the bake itself reports them).
pub fn manifest_model_bounds(assets_root: &Path) -> ModelBoundsMap {
    manifest_model_facts(assets_root).bounds
}

/// The triangles of a baked TMDL blob.
pub fn tmdl_tris(blob: &[u8]) -> usize {
    trino_core::render3d::Mesh::from_tmdl(blob).map_or(0, |mesh| mesh.index_count / 3)
}

/// `models/<name>` to the bind-pose box `(min, max)`.
pub type ModelBoundsMap = std::collections::BTreeMap<String, ([f32; 3], [f32; 3])>;
/// `models/<name>` to its submesh count (models with ranges only).
pub type SubmeshCounts = std::collections::BTreeMap<String, usize>;

/// The bind-pose box of a model as the PC bakes it, if it does.
pub(crate) fn pc_bounds(
    assets_root: &Path,
    decl: &crate::manifest::ModelDecl,
) -> Option<([f32; 3], [f32; 3])> {
    let source = crate::resolve_source(assets_root, crate::Platform::Pc, &decl.file).ok()?;
    tmdl_bounds(&bake_model(&source, &decl.options()).ok()?)
}

/// What the baked models tell a scene (`trino_scene::Library`): what `scene
/// check` and the scene bakers compare a scene with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelFacts {
    /// The boxes of `Auto` colliders.
    pub bounds: ModelBoundsMap,
    /// For each model with submeshes (TMDL `SUBM`, issue #177), how many.
    pub submeshes: SubmeshCounts,
    /// The levels the bake made of each model with `lods` (issue #376),
    /// nearest first: what `lod: Auto` draws.
    pub lods: std::collections::BTreeMap<String, Vec<trino_scene::ModelLod>>,
    /// The collision meshes ([`crate::collision::ground_meshes`]).
    pub collision: std::collections::BTreeMap<u32, std::sync::Arc<[u8]>>,
    /// The maps the manifest gives their glTF materials (issue #365, ADR
    /// 0121). None on a console, which draws no surface with maps.
    pub maps: ModelMapsMap,
    /// The surface palette each palette model is baked with (issue #367).
    pub palettes: std::collections::BTreeMap<String, String>,
    tris: std::collections::BTreeMap<String, usize>,
    /// A level to the model it is of and its error.
    levels: std::collections::BTreeMap<String, (String, f32)>,
}

impl ModelFacts {
    /// Note what the bake of `logical` made.
    pub(crate) fn add(
        &mut self,
        logical: &str,
        decl: &crate::manifest::ModelDecl,
        made: &crate::record::UnitBake,
    ) {
        if let Some(b) = made.bounds {
            self.bounds.insert(logical.into(), b);
        }
        if made.submeshes > 0 {
            self.submeshes.insert(logical.into(), made.submeshes);
        }
        self.tris.insert(logical.into(), made.tris);
        if let Some(palette) = &decl.palette {
            self.palettes.insert(logical.into(), palette.clone());
        }
        if let (Some(g), Some(error)) = (&decl.generated, made.lod_error) {
            let of = format!("models/{}", g.of);
            self.lods
                .entry(of.clone())
                .or_default()
                .push(trino_scene::ModelLod {
                    path: logical.into(),
                    error,
                    tris: made.tris,
                });
            self.levels.insert(logical.into(), (of, error));
        }
    }

    /// Once every model is in: the levels in their order, without those not
    /// worth drawing ([`useful_levels`]).
    pub(crate) fn settle(&mut self) {
        for (of, levels) in &mut self.lods {
            let full = self.tris.get(of).copied().unwrap_or(usize::MAX);
            *levels = useful_levels(full, std::mem::take(levels));
        }
    }

    /// These, with the levels of detail of `of`. A level's box and its
    /// submeshes are `of`'s where these have none ([`platform_boxes`]): an
    /// entity may name a level for itself, with an `Auto` collider.
    pub(crate) fn with_levels(mut self, of: &ModelFacts) -> ModelFacts {
        for level in of.levels.keys().filter(|l| !self.levels.contains_key(*l)) {
            if let Some(b) = of.bounds.get(level) {
                self.bounds.insert(level.clone(), *b);
            }
            if let Some(n) = of.submeshes.get(level) {
                self.submeshes.insert(level.clone(), *n);
            }
        }
        self.lods = of.lods.clone();
        self.levels = of.levels.clone();
        self
    }

    /// Whether `logical` is a generated level that `lod: Auto` never draws:
    /// no lighter than what is drawn before it ([`useful_levels`]).
    pub fn is_idle_level(&self, logical: &str) -> bool {
        let Some((of, _)) = self.levels.get(logical) else {
            return false;
        };
        let drawn = self.lods.get(of);
        !drawn.is_some_and(|l| l.iter().any(|l| l.path == logical))
    }

    /// The model `logical` is a generated level of, and its error in metres.
    pub(crate) fn level(&self, logical: &str) -> Option<(&str, f32)> {
        self.levels.get(logical).map(|(of, e)| (of.as_str(), *e))
    }

    /// Hand it to a scene's library.
    pub fn fill(self, lib: &mut trino_scene::Library) {
        lib.model_bounds = self.bounds;
        lib.collision = self.collision;
        lib.model_submeshes = self.submeshes;
        lib.model_lods = self.lods;
        lib.model_maps = self.maps;
        lib.model_palettes = self.palettes;
    }
}

/// The generated levels a scene draws: each with fewer triangles than what
/// is drawn before it (`full` for the first), and farther than it. A level
/// another reaches with as small an error is left out.
pub fn useful_levels(
    full: usize,
    mut levels: Vec<trino_scene::ModelLod>,
) -> Vec<trino_scene::ModelLod> {
    levels.sort_by(|a, b| a.error.total_cmp(&b.error).then(b.tris.cmp(&a.tris)));
    let mut out: Vec<trino_scene::ModelLod> = Vec::new();
    for l in levels {
        if l.tris >= out.last().map_or(full, |p| p.tris) {
            continue;
        }
        // No farther than the one before, and lighter.
        if out.last().is_some_and(|p| p.error >= l.error) {
            out.pop();
        }
        out.push(l);
    }
    out
}

/// [`ModelFacts`] of every model in `<assets_root>/manifest.toml`, baked as
/// the PC's. Models that fail to bake are skipped (the bake itself reports
/// them).
///
/// It bakes every model: a tool with several scenes asks once.
pub fn manifest_model_facts(assets_root: &Path) -> ModelFacts {
    platform_model_facts(assets_root, crate::Platform::Pc)
}

/// [`manifest_model_facts`] as `platform` has them: the levels of detail of
/// its own masters, how far each is from *its* full mesh. The boxes and the
/// submeshes stay the PC's, so that a collider is the same on every target.
pub fn platform_model_facts(assets_root: &Path, platform: crate::Platform) -> ModelFacts {
    let Ok(manifest) = crate::Manifest::load(&assets_root.join("manifest.toml")) else {
        return ModelFacts::default();
    };
    let (pc, made) = (crate::Platform::Pc, |platform, which: Which| {
        baked_facts(assets_root, &manifest, platform, which)
    });
    let mut facts = if platform == pc {
        made(pc, Which::All)
    } else {
        platform_boxes(assets_root, &manifest, platform).with_levels(&made(platform, Which::Levels))
    };
    facts.collision = crate::collision::ground_meshes(assets_root);
    facts
}

/// What every platform is told alike: the boxes and submeshes of the PC's
/// models. Of their levels only those `platform` makes from a master of its
/// own: from the same master a level is the same mesh, and the platform's bake
/// of it says as much. A model the platform does not bake has no such bake, so
/// its levels are here too.
pub(crate) fn platform_boxes(
    assets_root: &Path,
    manifest: &crate::Manifest,
    platform: crate::Platform,
) -> ModelFacts {
    let pc = crate::Platform::Pc;
    baked_facts(assets_root, manifest, pc, Which::Whole(platform))
}

#[derive(Clone, Copy, PartialEq)]
enum Which {
    All,
    /// No generated level, but for this platform's own ([`platform_boxes`]).
    Whole(crate::Platform),
    /// The levels and the models they are of.
    Levels,
}

fn baked_facts(
    assets_root: &Path,
    manifest: &crate::Manifest,
    platform: crate::Platform,
    which: Which,
) -> ModelFacts {
    let has = |d: &crate::manifest::ModelDecl| match which {
        Which::All => true,
        Which::Whole(of) => {
            let master = |p| crate::resolve_source(assets_root, p, &d.file).ok();
            d.generated.is_none()
                || crate::tier::model_tier(d, of).is_none()
                || master(of) != master(platform)
        }
        Which::Levels => d.generated.is_some() || d.lods.is_some(),
    };
    let models: Vec<_> = manifest.models.iter().filter(|(_, d)| has(d)).collect();
    let sources = ModelSources::new(manifest, models.iter().map(|(n, _)| n.as_str()));
    // (What a console is told of the PC's models has none.)
    let draws_maps = match which {
        Which::Whole(of) => !matches!(of, crate::Platform::N64 | crate::Platform::N3ds),
        _ => !matches!(platform, crate::Platform::N64 | crate::Platform::N3ds),
    };
    let baked = crate::par::map_ordered(crate::par::default_threads(), &models, |(name, decl)| {
        let source = crate::resolve_source(assets_root, platform, &decl.file).ok();
        let mut opts = decl.options_for(platform, name);
        if matches!(which, Which::Whole(_)) {
            // (A box and a count ask nothing of the light.)
            opts.ao = None;
        }
        let made = source
            .as_ref()
            .map(|s| sources.bake(manifest, name, s, &opts));
        sources.done(manifest, name);
        let (blob, lod_error) = made?.ok()?;
        let maps = (draws_maps && !decl.maps.is_empty())
            .then(|| source_maps(decl, &blob, &|| source.clone()))
            .flatten();
        Some((crate::record::UnitBake::of_model(&blob, lod_error), maps))
    });
    let mut facts = ModelFacts::default();
    for ((name, decl), made) in models.into_iter().zip(baked) {
        if let Some((made, maps)) = made {
            let logical = format!("models/{name}");
            facts.add(&logical, decl, &made);
            facts.maps.extend(maps.map(|m| (logical, m)));
        }
    }
    facts.settle();
    facts
}

/// `models/<name>` to the surface of each of its submeshes (one entry for a
/// model without them): what an entity draws it with when no material says
/// otherwise (`Library::model_maps`).
pub type ModelMapsMap = std::collections::BTreeMap<String, Vec<Option<trino_core::Surface>>>;

/// The maps the manifest gives its models' glTF materials (`[models.x]
/// maps`, issue #365, ADR 0121), by submesh, a level's like its model's.
/// `tmdl` gives the bake of a manifest's entry.
pub fn model_maps(
    assets_root: &Path,
    platform: crate::Platform,
    manifest: &crate::Manifest,
    tmdl: &dyn Fn(&str, &crate::manifest::ModelDecl) -> Option<Vec<u8>>,
) -> ModelMapsMap {
    let models = manifest.models.iter();
    models
        .filter(|(_, decl)| !decl.maps.is_empty())
        .filter_map(|(name, decl)| {
            let source = || crate::resolve_source(assets_root, platform, &decl.file).ok();
            let maps = source_maps(decl, &tmdl(name, decl)?, &source)?;
            Some((format!("models/{name}"), maps))
        })
        .collect()
}

/// [`maps_by_submesh`] of a model baked from `source`, whose materials' names
/// are read only when it has submeshes.
fn source_maps(
    decl: &crate::manifest::ModelDecl,
    blob: &[u8],
    source: &dyn Fn() -> Option<std::path::PathBuf>,
) -> Option<Vec<Option<trino_core::Surface>>> {
    let names = std::cell::OnceCell::new();
    let read = || source().map(|s| material_names(&s)).unwrap_or_default();
    let named = |_: usize, at: usize| names.get_or_init(read).get(at).cloned();
    maps_by_submesh(decl, blob, &named)
}

/// What each submesh of the baked `tmdl` is shaded by: `name` gives the name
/// of submesh `i`'s glTF material, whose place in the file comes with it.
pub fn maps_by_submesh(
    decl: &crate::manifest::ModelDecl,
    tmdl: &[u8],
    name: &dyn Fn(usize, usize) -> Option<String>,
) -> Option<Vec<Option<trino_core::Surface>>> {
    let mesh = trino_core::Mesh::from_tmdl(tmdl).ok()?;
    let of = |i: usize| {
        let maps = match mesh.submesh(i)?.material {
            trino_core::NO_MATERIAL => decl.maps.get("#default"),
            at => name(i, at as usize)
                .and_then(|n| decl.maps.get(&n))
                .or_else(|| decl.maps.get(&format!("#{at}"))),
        };
        Some(maps?.surface())
    };
    Some(match mesh.submesh_count() {
        // One surface: the one entry there is.
        0 => vec![decl.maps.values().next().map(|m| m.surface())],
        n => (0..n).map(of).collect(),
    })
}

/// The data maps a glTF's own materials name: what to put in `[models.x]
/// maps` once they are sprites. By material, then `normalTexture`,
/// `metallicRoughnessTexture` and `occlusionTexture`, each by its file, its
/// name or its place in the file.
pub fn gltf_map_names(path: &Path) -> Vec<(String, Vec<(&'static str, String)>)> {
    let Ok(gltf) = gltf::Gltf::open(path) else {
        return Vec::new();
    };
    let name = |t: gltf::Texture| {
        let image = t.source();
        match image.source() {
            gltf::image::Source::Uri { uri, .. } if !uri.starts_with("data:") => uri.to_string(),
            _ => match image.name() {
                Some(n) => n.to_string(),
                None => format!("image #{}", image.index()),
            },
        }
    };
    gltf.materials()
        .enumerate()
        .filter_map(|(i, m)| {
            let rough = m.pbr_metallic_roughness().metallic_roughness_texture();
            let maps: Vec<_> = [
                ("normalTexture", m.normal_texture().map(|t| t.texture())),
                ("metallicRoughnessTexture", rough.map(|t| t.texture())),
                (
                    "occlusionTexture",
                    m.occlusion_texture().map(|t| t.texture()),
                ),
            ]
            .into_iter()
            .filter_map(|(field, t)| Some((field, name(t?))))
            .collect();
            let called = m.name().map_or_else(|| format!("#{i}"), String::from);
            (!maps.is_empty()).then_some((called, maps))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertex_order_follows_first_use() {
        // Two quads whose triangles were exported interleaved (q0a, q1a,
        // q0b, q1b) with scattered vertex numbers.
        let mut m = MeshData {
            positions: (0..8).map(|i| [i as f32, 0.0, 0.0]).collect(),
            normals: vec![[0.0, 1.0, 0.0]; 8],
            colors: (0..8).map(|i| [i as u8, 0, 0, 255]).collect(),
            indices: vec![0, 4, 2, 1, 5, 3, 0, 2, 6, 1, 3, 7],
            ..MeshData::default()
        };
        let before: Vec<[f32; 3]> = m.indices.iter().map(|&i| m.positions[i as usize]).collect();
        m.optimize_vertex_order();
        // Each quad's triangles are now adjacent, numbered in first-use order.
        assert_eq!(m.indices, vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);
        // Same triangles (and windings), same per-vertex data.
        let after: Vec<[f32; 3]> = m.indices.iter().map(|&i| m.positions[i as usize]).collect();
        let mut tb: Vec<_> = before.chunks(3).map(|t| format!("{t:?}")).collect();
        let mut ta: Vec<_> = after.chunks(3).map(|t| format!("{t:?}")).collect();
        tb.sort();
        ta.sort();
        assert_eq!(ta, tb);
        for (p, c) in m.positions.iter().zip(&m.colors) {
            assert_eq!(p[0] as u8, c[0]);
        }
        // An already-local mesh is left exactly as it was.
        let local = m.clone();
        m.optimize_vertex_order();
        assert_eq!(m.indices, local.indices);
        assert_eq!(m.positions, local.positions);
    }

    #[test]
    fn color0_is_linear_and_round_trips_every_byte() {
        // What Blender writes for a color painted as sRGB (200, 120, 80):
        // linear values, quantized to 16-bit normalized.
        let blender = [
            37_852.0 / 65535.0,
            12_309.0 / 65535.0,
            5_257.0 / 65535.0,
            1.0,
        ];
        assert_eq!(color0_to_display(blender), [200, 120, 80, 255]);
        // Every display byte survives sRGB -> linear f32 -> display (what
        // the generators in xtask write and the bake reads).
        for b in 0..=255u8 {
            let c = b as f64 / 255.0;
            let l = if c <= 0.040_45 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            } as f32;
            let a = b as f32 / 255.0;
            assert_eq!(color0_to_display([l, l, l, a]), [b, b, b, b], "byte {b}");
        }
    }

    #[test]
    fn textured_gltf_keeps_texcoords() {
        // A real-world textured asset (KayKit, CC0): with `texture` the
        // bake keeps TEXCOORD_0 instead of sampling the atlas into colors.
        let door = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/shared/models/castle64/door_kaykit.glb");
        let opts = ModelOptions {
            texture: Some("sprites/brick".into()),
            ..ModelOptions::default()
        };
        let blob = bake_model(&door, &opts).unwrap();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert!(mesh.has_uvs());
        assert_eq!(
            mesh.default_texture(),
            Some(trino_core::SpriteId::from_path("sprites/brick"))
        );
        let distinct = (0..mesh.vertex_count)
            .map(|i| mesh.uv(i))
            .filter(|uv| uv.x != 0.0 || uv.y != 0.0)
            .count();
        assert!(distinct > mesh.vertex_count / 2, "UVs were read");
        // Untextured bake of the same file: no UV section at all.
        let plain = bake_model(&door, &ModelOptions::default()).unwrap();
        assert!(!Mesh::from_tmdl(&plain).unwrap().has_uvs());
        assert!(plain.len() < blob.len());
    }

    #[test]
    fn affine_inverse_undoes_the_matrix() {
        let trs = Trs {
            t: [1.0, 2.0, -3.0],
            r: normalize_quat([0.3, -0.2, 0.5, 0.8]),
            s: [2.0, 1.0, 0.5],
        };
        let m = trs.matrix();
        let id = mat_mul(m, affine_inverse(&m));
        for c in 0..4 {
            for r in 0..4 {
                assert!((id[c][r] - IDENTITY[c][r]).abs() < 1e-4, "{id:?}");
            }
        }
    }

    #[test]
    fn trs_matrix_round_trips() {
        let trs = Trs {
            t: [1.0, 2.0, -3.0],
            r: normalize_quat([0.3, -0.2, 0.5, 0.8]),
            s: [2.0, 1.5, 0.5],
        };
        let back = Trs::from_matrix(&trs.matrix());
        for i in 0..3 {
            assert!((back.t[i] - trs.t[i]).abs() < 1e-4);
            assert!((back.s[i] - trs.s[i]).abs() < 1e-4);
        }
        let dot: f32 = (0..4).map(|i| back.r[i] * trs.r[i]).sum();
        assert!(dot.abs() > 0.9999, "{back:?} vs {trs:?}");
    }

    #[test]
    fn engine_trs_matches_pipeline_trs() {
        // The core's Mat34::from_trs (row-major) must agree with the bake's
        // column-major matrix — they describe the same joints.
        let trs = Trs {
            t: [1.0, 2.0, -3.0],
            r: normalize_quat([0.3, -0.2, 0.5, 0.8]),
            s: [2.0, 1.5, 0.5],
        };
        let a = trs.matrix();
        let b = Mat34::from_trs(
            Vec3::new(trs.t[0], trs.t[1], trs.t[2]),
            trino_core::Quat::new(trs.r[0], trs.r[1], trs.r[2], trs.r[3]),
            Vec3::new(trs.s[0], trs.s[1], trs.s[2]),
        );
        for (r, row) in b.m.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                assert!((a[c][r] - v).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn encode_appends_bounds_covering_the_mesh() {
        let data = crate::primitive::Primitive::default().build();
        let blob = data.encode().unwrap();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let (c, r) = mesh.bounds().unwrap();
        for i in 0..mesh.vertex_count {
            let d = mesh.position(i) - c;
            assert!((d.x * d.x + d.y * d.y + d.z * d.z).sqrt() <= r);
        }
    }

    #[test]
    fn trs_mirror_x_equals_similarity_transform() {
        let orig = Trs {
            t: [1.25, -0.5, 2.75],
            r: normalize_quat([0.3, -0.2, 0.5, 0.8]),
            s: [1.5, 0.75, 2.0],
        };
        let mut mirrored = orig;
        mirrored.mirror_x();
        let s: Mat4 = [
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let expected = mat_mul(mat_mul(s, orig.matrix()), s);
        let got = mirrored.matrix();
        for c in 0..4 {
            for r in 0..4 {
                assert!(
                    (got[c][r] - expected[c][r]).abs() < 1e-5,
                    "col {c} row {r}: got {} expected {}",
                    got[c][r],
                    expected[c][r]
                );
            }
        }
        // Involution: mirroring twice returns the original transform.
        mirrored.mirror_x();
        assert_eq!(mirrored, orig);
    }

    #[test]
    fn outline_normals_weld_hard_edges_ignoring_edited_shading_normals() {
        // A hard-edged box (24 vertices, 12 triangles): duplicate vertices at
        // each of the 8 corners have perpendicular face normals, and we
        // overwrite shading normals with +Y to mimic edited face normals.
        let mut data = crate::primitive::Primitive::default().build();
        let plain_blob = data.encode().unwrap();
        assert!(!Mesh::from_tmdl(&plain_blob).unwrap().has_toon());

        data.normals.fill([0.0, 1.0, 0.0]);
        data.compute_outline_normals();
        let blob = data.encode().unwrap();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert!(mesh.has_toon() && mesh.has_toon_normals());
        // Every corner's welded smooth normal points outward along the corner
        // diagonal (±1/√3, ±1/√3, ±1/√3), matching sign of position.
        let inv_sqrt3 = 1.0 / 3.0f32.sqrt();
        for i in 0..mesh.vertex_count {
            let p = mesh.position(i);
            let n = mesh.outline_normal(i);
            for (pc, nc) in [(p.x, n.x), (p.y, n.y), (p.z, n.z)] {
                let want = if pc >= 0.0 { inv_sqrt3 } else { -inv_sqrt3 };
                assert!(
                    (nc - want).abs() < 0.03,
                    "v{i}: pos={p:?} smooth={n:?} want={want}"
                );
            }
        }
    }

    #[test]
    fn outline_hull_appends_inverted_shell_keeping_joints_and_line_mask() {
        let mut data = crate::rig::chain(3, 8, 6, 1.0, crate::rig::Binding::Rigid, 4);
        let base_verts = data.positions.len();
        let base_tris = data.indices.len() / 3;
        data.toon_attrs = vec![[128, 255]; base_verts];
        data.append_outline_hull(OutlineHullDecl {
            width_cm: 0.8,
            color: [42, 28, 32],
        })
        .unwrap();
        assert_eq!(data.positions.len(), base_verts * 2);
        assert_eq!(data.indices.len() / 3, base_tris * 2);
        let skel = data.skeleton.as_ref().unwrap();
        assert_eq!(skel.joint_of_vertex.len(), base_verts * 2);
        for i in 0..base_verts {
            assert_eq!(
                skel.joint_of_vertex[base_verts + i],
                skel.joint_of_vertex[i]
            );
            assert_eq!(data.colors[base_verts + i], [42, 28, 32, 255]);
            // Hull vertex moved outward by ~0.8 cm.
            let a = data.positions[i];
            let b = data.positions[base_verts + i];
            let d = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
            assert!((d - 0.008).abs() < 1e-4, "v{i}: push={d}");
        }
        // Console bake strips TOON while keeping the baked hull triangles.
        data.toon_attrs.clear();
        data.toon_normals.clear();
        let blob = data.encode().unwrap();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert!(!mesh.has_toon());
        assert_eq!(mesh.index_count / 3, base_tris * 2);
    }

    #[test]
    fn model_decl_options_split_pc_web_toon_and_console_hull() {
        let m: crate::manifest::ModelDecl = toml::from_str(
            r#"
            file = "models/hero.glb"
            outline_normals = true
            outline_hull = { width_cm = 0.8, color = [42, 28, 32] }
            "#,
        )
        .unwrap();
        let pc = m.options_for(crate::Platform::Pc, "hero");
        assert!(pc.write_toon && pc.outline_normals && pc.outline_hull.is_none());
        let web = m.options_for(crate::Platform::Web, "hero");
        assert!(web.write_toon && web.outline_normals && web.outline_hull.is_none());
        let n64 = m.options_for(crate::Platform::N64, "hero");
        assert!(!n64.write_toon && !n64.outline_normals && n64.outline_hull.is_some());
        let n3ds = m.options_for(crate::Platform::N3ds, "hero");
        assert!(!n3ds.write_toon && !n3ds.outline_normals && n3ds.outline_hull.is_some());
    }
}
