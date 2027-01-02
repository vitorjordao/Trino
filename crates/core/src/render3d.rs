//! Software transform & lighting: the engine's whole 3D pipeline (Fase 7).
//!
//! Design (see `docs/adr/0003-software-tnl-3d.md`): the N64 is the ceiling,
//! and for the mesh budgets Trino targets, transforming vertices on the CPU
//! and handing the backends nothing but **screen-space colored triangles**
//! beats integrating three different hardware T&L stacks. Backends only
//! rasterize (`rdpq_triangle` / `C2D_DrawTriangle` / a wgpu vertex-color
//! pipeline); everything above that — model/view transform, perspective,
//! gouraud lighting, backface cull, painter's sort — lives here, in pure
//! deterministic f32, identical on every target.
//!
//! Textures (v2): a mesh with a `TXUV` section carries one UV per vertex
//! and may name a default texture (`TXID`, a sprite handle); `ModelParams::
//! texture` overrides it per draw. **One texture per draw** — the N64 TMEM
//! holds one ≤ 4 KB texture at a time — sampled with wrap-around (tiling)
//! and modulated by the lit vertex color. UVs are interpolated through
//! clipping and depth subdivision; each [`ScreenTri`] carries per-vertex
//! `uv` and view depth `w`, so every backend rasterizes perspective-correct
//! (RDP with W on N64, clip-space w on PC/3DS).
//!
//! Surface materials ([`ModelParams`]: tint, emissive, flat/gouraud/unlit
//! shading, double-sided, a palette for the mesh's color slots), the light (colored directional + ambient) and
//! distance fog are all evaluated here, per vertex — so every target gets
//! them for free. Animated models carry a **rigid skeleton** in their TMDL
//! blob (each vertex follows exactly one joint — the N64-era limb model):
//! [`Mesh::pose`] samples a baked clip into per-joint matrices on the stack.
//!
//! Triangles are clipped against the near plane and a guard-band frustum
//! (1.5x the screen), so geometry that crosses the near plane stays visible
//! and every projected coordinate stays bounded — important for the N64 RDP,
//! whose edge coefficients are fixed-point and overflow on huge offscreen
//! coordinates.
//!
//! Occlusion is **z-buffered**: every vertex carries a normalized depth
//! ([`ScreenTri::z`]) that the PC writes to a wgpu depth buffer, the N64 to
//! the RDP hardware z-buffer and the 3DS to citro2d's per-draw depth (one
//! value per triangle there). Interpenetrating geometry resolves per pixel
//! — something no painter's sort can do. On top of that:
//!
//! - Edges spanning more than [`DEPTH_SPLIT`] units of view depth are
//!   recursively bisected (per-edge rule — neighbors split shared edges at
//!   identical points, no T-junction cracks) in fogged, textured and
//!   translucent draws ([`split_policy`]). Opaque draws don't need it: the
//!   per-vertex depth is affine in screen space, so the z-buffer gets the
//!   same depth from an unsplit triangle.
//! - Backends still batch consecutive `draw_model` calls and sort the batch
//!   far-to-near by [`ScreenTri::depth`] (farthest vertex) — the tie-break
//!   for equal depths and the correct blending order.

use crate::light::{LightKind, LocalLight, MAX_VERTEX_LIGHTS};
use crate::math::{Color, Vec2, Vec3};
use crate::math3d::{Mat34, Quat};

mod hw;
mod lit;
mod pc;
mod pose_cache;
use crate::render::{AnimRef, ClipId, DetailTexture, ModelParams, Shading, SpriteId, TexFilter};
pub use hw::{
    GpuDraw, GpuReject, GpuWater, gpu_check, gpu_check_mv, gpu_mesh_check, gpu_screen_matrix,
    gpu_water,
};
pub use lit::{
    RING_SEGMENTS, RING_VERTS, Ring, SurfaceScratch, SurfaceVert, WaterRsp, ring_flat, ring_on_rsp,
    ring_world, ripple_over_surface, ripple_ring_count, rsp_ring_mask, rsp_water_rings,
    tessellate_ripples, tessellate_ripples_except, tessellate_surface, tessellate_water_surface,
    water_plane, water_rings, water_rings_with, water_rsp, water_rsp_frame, water_vertex,
};
pub use pc::{
    PcGpuReject, pc_gpu_check, pc_gpu_mesh_check, pc_offscreen, pc_sort_depth, pc_translucent,
};
pub use pose_cache::{POSE_CACHE_ENTRIES, PoseCache, PoseCacheEntry};

/// Mesh blob format ("TMDL", little-endian):
/// `u32 vertex_count, u32 index_count`, then `positions f32*3*v`,
/// `normals f32*3*v`, `colors u8*4*v`, `indices u16*i`.
///
/// Optional **sections** follow, each `tag[4] u32 len payload[len]`;
/// readers skip unknown tags (forward compatible, old blobs stay valid):
///
/// - `BNDS`: bounding sphere `center f32*3, radius f32` in model space,
///   covering every animation frame — lets [`tessellate`] skip whole meshes
///   outside the frustum.
/// - `SKEL`: rigid skeleton. `u32 joint_count`, `u8 joint_of_vertex * v`,
///   then per joint `i32 parent (-1 = root, parents precede children)`,
///   `inverse bind Mat34 (12 f32, row-major)`, `rest t f32*3 q f32*4 s f32*3`.
/// - `ANIM` (after `SKEL`): `u32 clip_count`, then per clip `u32 name hash`
///   ([`ClipId`]), `f32 fps`, `u32 frame_count`, `u32 flags (bit0 = loop)`,
///   then `frame_count * joint_count` samples of `t3 q4 s3` f32,
///   frame-major.
/// - `TXUV`: texture coordinates, `f32 u, f32 v` per vertex (0..1 spans the
///   texture once; values outside repeat).
/// - `TXID`: `u32` sprite handle of the default texture.
/// - `SKW2` (after `SKEL`, opt-in smooth skinning): per vertex `u8 joint2,
///   u8 weight2` — the vertex blends from its `SKEL` joint toward `joint2`
///   by `weight2 / 255` (two-bone linear blend). Meshes without it stay
///   rigid (the N64-era look, and cheaper).
/// - `SKW4` (issue #178, after `SKEL`, the PC and Web tier): four-weight
///   smooth skinning, per vertex `u8 joint1, joint2, joint3, u8 weight1,
///   weight2, weight3`. The vertex follows its `SKEL` joint with weight
///   `(255 - w1 - w2 - w3) / 255` and joints 1..3 with `wN / 255`; a zero
///   weight is unused, the three weights sum to at most 255 and every
///   joint is in range. It replaces `SKW2` when both are there. The
///   consoles refuse it ([`MeshError::TooManyWeights`]): a model that needs
///   it ships a per-platform variant (ADR 0009, ADR 0055). `SKEL` itself
///   holds up to [`MAX_JOINTS_WIDE`] joints on the PC and the Web
///   ([`POSE_JOINTS`]).
/// - `ANMC` (issue #65, after `SKEL`, instead of `ANIM`): the clips as
///   compressed tracks, decoded on the fly ([`crate::anim::anmc`]).
/// - `IKCH` (issue #65, after `SKEL`): foot IK chains, `u8 legs, u8 pelvis
///   (0xFF none)`, then `legs × (u8 hip, u8 knee, u8 foot)`
///   ([`crate::anim::ik`]).
/// - `ROOT` (issue #65): root motion the bake took out of clips. `u32
///   count`, then per clip `u32 clip id, f32 fps, u32 frames` and `frames *
///   (f32 x, f32 z, f32 yaw)`, cumulative from frame 0
///   ([`crate::anim::RootTrack`]). The clip's root joint stays in place.
/// - `AEVT` (issue #65): timeline events. `u32 count`, then per clip `u32
///   clip id, u32 n` and `n * (f32 time, u32 event id, u32 sound id or 0)`
///   ([`crate::anim::EventTrack`]). Neither section is read by the T&L.
/// - `SLOT`: per vertex `u8` color slot, 0..=4. Slot 0 keeps the baked
///   color; slot `s` multiplies the vertex RGB by entry `s - 1` of the
///   draw's [`ModelParams::palette`] (before tint and lighting). Baked only
///   when some vertex has a non-zero slot (glTF attribute `_SLOT`).
/// - `UV2 ` (issue #366, ADR 0129): per vertex a second texture coordinate,
///   `f32 u, f32 v`: of a projected decal over a marched surface, that
///   surface's. Read on the PC and the Web, which alone march.
/// - `FLUT` (issue #374, ADR 0130): per vertex `u8` leaf flutter mask,
///   0..=254 (0 stiff, 254 shakes fully), glTF attribute `_FLUTTER`. Read on
///   the PC and the Web, which alone sway; a mesh without it shakes by its
///   height above the root.
/// - `SUBM` (issue #177, ADR 0059): the index array split into **submeshes**,
///   one per material. `u32 count` (1..=[`MAX_SUBMESHES`]), then per submesh
///   [`SUBMESH_BYTES`] bytes: `u32 first_index, u32 index_count` (both
///   multiples of 3, the ranges ascending and disjoint), `u32 texture`
///   (sprite handle, 0 = the model's `TXID`), `u32 material` (the source
///   material slot, [`NO_MATERIAL`] = none), `u32 flags` (bit 0: every
///   vertex it uses is opaque), `center f32*3, radius f32` (its bounding
///   sphere, over every animation frame). A draw names one submesh
///   ([`ModelParams::submesh`]) or all of them. Written only when a model
///   has two or more, so every other model is byte for byte what it was.
/// - `MRKR` (issue #180): model markers, the glTF empties (hand sockets,
///   hinge and pin points). `u32 count`, then per marker `u8 joint`
///   ([`MARKER_NO_JOINT`]: none, the matrix is in model space), `u8 name_len`,
///   `name` (UTF-8, at most [`MAX_MARKER_NAME`] bytes) and `local Mat34 (12
///   f32, row-major)`: the marker in its joint's space at the rest pose
///   ([`Marker`]). Not read by the T&L.
/// - `JBND` (issue #180, after `SKEL`, opt-in `joint_bounds`): a box per
///   joint that owns vertices, in that joint's space at the bind pose. `u32
///   count`, then per entry `u8 joint, min f32*3, max f32*3`
///   ([`Mesh::joint_bounds`]). Not read by the T&L.
/// - `SURF` (issue #367, ADR 0123; PC and Web only): what each vertex of a
///   model with a surface palette is. `u32 flags` (0), `u32` the palette's
///   id ([`Mesh::surf_palette`]), then 4 bytes per vertex: entry index
///   (0..=15), dirt, occlusion (255: none), free ([`Mesh::surf`]). The consoles' bake puts the entries' mean colors in
///   the vertex colors instead.
/// - `HLPR` (issue #396, ADR 0114, after `SKEL`): helper joint rules
///   (twist and bend correctives) evaluated after clips, layers and foot IK.
///   Compiled out of N64 (`target_os = "none"`), skipped by older readers.
/// - `SPRG` (issue #399, ADR 0114, after `SKEL`): spring joint chains and
///   sphere/capsule body colliders ([`crate::anim::SpringRig`]). Not read by
///   the T&L; skipped by older readers.
pub const TMDL_MAGIC: &[u8; 4] = b"TMDL";

/// The body of the first section `tag` of a TMDL blob, if any (sections
/// [`Mesh`] does not keep, read by the tools and by `trino_core::anim`).
pub fn tmdl_section<'a>(bytes: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    if bytes.len() < 12 || &bytes[0..4] != TMDL_MAGIC {
        return None;
    }
    let v = rd_u32(bytes, 4) as usize;
    let i = rd_u32(bytes, 8) as usize;
    let mut at = 12usize
        .checked_add(v.checked_mul(28)?)?
        .checked_add(i.checked_mul(2)?)?;
    while bytes.len() >= at + 8 {
        let len = rd_u32(bytes, at + 4) as usize;
        let body_at = at + 8;
        let body = bytes.get(body_at..body_at.checked_add(len)?)?;
        if &bytes[at..at + 4] == tag {
            return Some(body);
        }
        at = body_at + len;
    }
    None
}

/// Highest color slot a vertex may name (`SLOT`): the palette has
/// [`MAX_SLOT`] entries ([`crate::Palette`]).
pub const MAX_SLOT: u8 = 4;

/// The joint a `MRKR` entry names when no joint owns the marker (a static
/// model's, or one under no joint): its matrix is in model space.
pub const MARKER_NO_JOINT: u8 = 0xFF;

/// Most markers a model may bake (`MRKR`).
pub const MAX_MARKERS: usize = 64;

/// Longest marker name, in bytes.
pub const MAX_MARKER_NAME: usize = 63;

const MARKER_MATRIX_BYTES: usize = 12 * 4;
const JBND_ENTRY_BYTES: usize = 1 + 6 * 4;

/// Most joints a console skeleton may have (the N64 and the 3DS,
/// [`Caps::max_joints`](crate::Caps::max_joints)). Joint matrices live on
/// the stack during [`tessellate`] (no allocator on consoles); 32 rigid
/// joints is above what N64-era characters used.
pub const MAX_JOINTS: usize = 32;

/// Most joints a skeleton may have on the PC and the Web (issue #178, ADR
/// 0055): a humanoid with fingers is 55 to 65, a quadruped with a tail and
/// a face rig more. The bake refuses past it, and past [`MAX_JOINTS`] for
/// the consoles.
pub const MAX_JOINTS_WIDE: usize = 128;

/// Most weights per vertex the PC and the Web skin with (`SKW4`); the
/// consoles keep [`MAX_CONSOLE_WEIGHTS`] (`SKW2`).
pub const MAX_SKIN_WEIGHTS: usize = 4;

/// Most weights per vertex on the N64 and the 3DS (`SKW2`, opt-in).
pub const MAX_CONSOLE_WEIGHTS: usize = 2;

/// Joints the code of this build holds on the stack: [`MAX_JOINTS`] on a
/// console, [`MAX_JOINTS_WIDE`] elsewhere. The N64 and 3DS stacks, and
/// their ROM, are the ones of before the tier: the wide path is not built
/// for them.
#[cfg(any(target_os = "none", target_os = "horizon"))]
pub const POSE_JOINTS: usize = MAX_JOINTS;
/// See the console value.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub const POSE_JOINTS: usize = MAX_JOINTS_WIDE;

/// Most submeshes (`SUBM`) a model may have: the materials of one mesh.
/// A model with more is refused at the bake, with the way out (merge
/// materials), and by [`Mesh::from_tmdl`].
pub const MAX_SUBMESHES: usize = 8;

/// Bytes of one `SUBM` record.
pub const SUBMESH_BYTES: usize = 36;

/// [`Submesh::material`] of a submesh whose source has no material slot (a
/// fake object, or the glTF default material).
pub const NO_MATERIAL: u32 = u32::MAX;

/// One submesh of a model (`SUBM`): the triangles that share a material.
/// [`Mesh::submesh`] reads it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Submesh {
    /// Its first index in the model's index array (a multiple of 3).
    pub first_index: u32,
    /// Its indices (a multiple of 3): `index_count / 3` triangles.
    pub index_count: u32,
    /// Its baked default texture; `None` = the model's ([`Mesh::default_texture`]).
    pub texture: Option<SpriteId>,
    /// The source material's slot (a glTF material index), or [`NO_MATERIAL`].
    /// Tools and the importers map a submesh back to its material by it.
    pub material: u32,
    /// Every vertex it uses is opaque: a translucent submesh next to an
    /// opaque one draws each its own way.
    pub opaque: bool,
    /// Its bounding sphere in model space, over every animation frame.
    pub bounds: (Vec3, f32),
}

impl Submesh {
    /// Triangles in it.
    pub const fn triangles(&self) -> u32 {
        self.index_count / 3
    }
}

const JOINT_BYTES: usize = 4 + 12 * 4 + 10 * 4;
const SAMPLE_BYTES: usize = 10 * 4;
const CLIP_HEADER: usize = 16;

/// A parsed (borrowed) mesh — zero-copy over the baked blob.
#[derive(Clone, Copy, Debug)]
pub struct Mesh<'a> {
    // Per-vertex records as fixed-size arrays: a fetch is one bounds check
    // plus constant-index byte loads, not one check per byte (the hot T&L
    // loop reads three of them per vertex).
    positions: &'a [[u8; 12]],
    normals: &'a [[u8; 12]],
    colors: &'a [[u8; 4]],
    indices: &'a [[u8; 2]],
    pub vertex_count: usize,
    pub index_count: usize,
    bounds: Option<(Vec3, f32)>,
    skeleton: Option<Skeleton<'a>>,
    uvs: Option<&'a [[u8; 8]]>,
    texture: Option<SpriteId>,
    /// `SKW2`: (joint2, weight2) per vertex.
    blend: Option<&'a [u8]>,
    /// `SKW4`: (joint1..3, weight1..3) per vertex, six bytes (PC and Web).
    wide: Option<&'a [u8]>,
    /// `SLOT`: color slot (0..=[`MAX_SLOT`]) per vertex.
    slots: Option<&'a [u8]>,
    /// `FLUT`: how much each vertex shakes in the wind, 0..=254.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    flutter: Option<&'a [u8]>,
    /// `SUBM`: the submesh records (empty: one submesh, the whole mesh).
    submeshes: &'a [[u8; SUBMESH_BYTES]],
    /// `MRKR`: the section body, `u32 count` first (empty: no markers),
    /// checked once at parse.
    markers: &'a [u8],
    /// `JBND`: the section body, `u32 count` first (empty: none baked),
    /// checked once at parse.
    joint_bounds: &'a [u8],
    /// `TOON`: per-vertex `[ramp_bias, line_width]` bytes (PC and Web only).
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    toon_attrs: Option<&'a [[u8; 2]]>,
    /// `TOON`: optional welded smooth normals `[nx, ny, nz]` snorm `i8` stored
    /// as raw bytes (PC and Web only).
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    toon_normals: Option<&'a [[u8; 3]]>,
    /// `SURF`: per-vertex surface values of a palette model (PC and Web
    /// only).
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    surf: Option<&'a [[u8; 4]]>,
    /// The id of the palette the surface values were baked against.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    surf_palette: u32,
    /// `RLFW`: what of a parallax's depth the march draws at each vertex
    /// (PC and Web: nothing else marches).
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    march: Option<&'a [u8]>,
    /// `UV2 `: a second texture coordinate, two `f32` a vertex. A decal over
    /// a marched surface holds that surface's (PC and Web).
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    uv2: Option<&'a [[u8; 8]]>,
    /// `SPRG` (issue #399): spring joint chains and body colliders (empty:
    /// none baked), checked once at parse. Compiled out of N64.
    #[cfg(not(target_os = "none"))]
    springs: &'a [u8],
    /// Every vertex color has alpha 255 (checked once, at parse).
    opaque: bool,
    /// Every normal has unit length (checked once, at parse): the
    /// model-space lighting path relies on it.
    unit_normals: bool,
    /// Every normal lies on a coordinate axis (boxes): model-space lighting
    /// then holds under non-uniform scale too.
    axis_normals: bool,
    /// The longest triangle edge, squared, in model units (checked once, at
    /// parse): a fogged draw whose edges are all shorter than [`DEPTH_SPLIT`]
    /// in view space needs no split, so the RSP may fog it ([`rsp_fog_check`]).
    max_edge2: f32,
    /// The largest |x|, |y| and |z| of any triangle edge (checked at parse):
    /// a tighter depth bound than the length for long thin edges.
    edge_box: Vec3,
}

/// Rigid skeleton + clips (borrowed from the blob).
#[derive(Clone, Copy, Debug)]
struct Skeleton<'a> {
    joint_of_vertex: &'a [u8],
    joints: &'a [u8],
    joint_count: usize,
    clips: &'a [u8],
    clip_count: usize,
    /// The clips are `ANMC` (compressed tracks), not `ANIM` samples.
    compressed: bool,
    /// Foot IK chains (`IKCH`; `legs == 0`: none).
    ik: crate::anim::ik::Chains,
    /// Helper joint rules (`HLPR`, issue #396): evaluated after clips, layers
    /// and foot IK. Compiled out of N64 (`target_os = "none"`).
    #[cfg(not(target_os = "none"))]
    helpers: &'a [u8],
    /// The renderer's pose table this frame ([`Mesh::with_poses`]): what
    /// an [`AnimRef::pose`] slot points at. Empty: every pose is its
    /// `AnimRef`'s three clips.
    poses: &'a [crate::anim::AnimPose],
    /// The renderer's [`PoseCache`] entries ([`Mesh::with_pose_cache`]):
    /// inertial offsets and additive references kept across frames.
    cache: &'a [PoseCacheEntry],
    /// The pose the game gave as matrices ([`Mesh::with_joints`]), which
    /// wins over any clip. Compiled in for PC, Web and 3DS (`horizon`); out
    /// of N64 (`none`).
    #[cfg(not(target_os = "none"))]
    given: Option<&'a [Mat34]>,
}

/// Where each part of a validated TMDL blob lives (byte spans), so a
/// backend can rebuild its [`Mesh`] on every draw without parsing or
/// validating again ([`Mesh::layout`] at register, [`Mesh::from_layout`] per
/// draw). Only valid for the blob it was taken from.
#[derive(Clone, Copy, Debug)]
pub struct MeshLayout {
    positions: Span,
    normals: Span,
    colors: Span,
    indices: Span,
    vertex_count: usize,
    index_count: usize,
    bounds: Option<(Vec3, f32)>,
    skeleton: Option<SkeletonLayout>,
    uvs: Option<Span>,
    texture: Option<SpriteId>,
    blend: Option<Span>,
    // Not held on a console (it refuses `SKW4`): a layout is kept per model
    // and per memo slot there, and the base N64's heap is tight.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    wide: Option<Span>,
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    toon_attrs: Option<Span>,
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    toon_normals: Option<Span>,
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    surf: Option<Span>,
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    surf_palette: u32,
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    march: Option<Span>,
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    uv2: Option<Span>,
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    flutter: Option<Span>,
    slots: Option<Span>,
    submeshes: Span,
    opaque: bool,
    unit_normals: bool,
    axis_normals: bool,
    max_edge2: f32,
    edge_box: Vec3,
}

/// Whether a normal lies along one of the axes.
#[inline(always)]
fn along_an_axis(n: Vec3) -> bool {
    [n.x, n.y, n.z].iter().filter(|c| c.abs() < 1e-6).count() == 2
}

impl MeshLayout {
    /// The mesh's bounding sphere ([`Mesh::bounds`]) without rebuilding
    /// the mesh.
    pub fn bounds(&self) -> Option<(Vec3, f32)> {
        self.bounds
    }

    /// The layout of a [`crate::DynamicMesh`] nobody wrote as a blob:
    /// [`Mesh::from_layout`] over no bytes gives a mesh with its counts,
    /// sphere, texture and opacity, which is all a draw is decided by, and
    /// **no vertices** (reading one panics). A backend whose hardware
    /// transforms the mesh reads the game's own vertices instead.
    pub fn without_vertices(mesh: &crate::DynamicMesh<'_>) -> MeshLayout {
        let none = Span::of(&[], &[]);
        MeshLayout {
            positions: none,
            normals: none,
            colors: none,
            indices: none,
            vertex_count: mesh.vertices.len(),
            index_count: mesh.indices.len(),
            bounds: Some(mesh.bounds()),
            skeleton: None,
            uvs: mesh.uvs.then_some(none),
            texture: mesh.texture.filter(|_| mesh.uvs),
            blend: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            wide: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            toon_attrs: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            toon_normals: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            surf: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            surf_palette: 0,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            march: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            uv2: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            flutter: None,
            slots: None,
            submeshes: none,
            opaque: mesh.vertices.iter().all(|v| v.color.a == 255),
            // (What a stretched draw's normals go by: `Mesh::skewed_by`.)
            axis_normals: mesh.vertices.iter().all(|v| along_an_axis(v.normal)),
            // The CPU T&L's facts, for the vertices it would read.
            unit_normals: false,
            max_edge2: f32::INFINITY,
            edge_box: Vec3::ZERO,
        }
    }

    /// Whether the mesh has vertices to read
    /// ([`without_vertices`](Self::without_vertices),
    /// [`Mesh::without_vertices`]).
    pub fn has_vertices(&self) -> bool {
        self.positions.len != 0 || self.vertex_count == 0
    }

    /// The model's submeshes ([`Mesh::submesh_count`]) without rebuilding
    /// the mesh: 0 for a model without a `SUBM` section.
    #[inline]
    pub fn submesh_count(&self) -> usize {
        self.submeshes.len / SUBMESH_BYTES
    }

    /// The [`ModelParams::submesh`] a draw of this model needs in a table
    /// keyed by `(model, submesh)` (the PC's resident GPU meshes, the RSP
    /// copies): the selection itself for a model with submeshes, and 0 for
    /// one without (its one submesh is the whole mesh, whichever of 0 and 1
    /// the draw names).
    #[inline]
    pub fn submesh_slot(&self, sel: u8) -> u8 {
        if self.submeshes.len == 0 { 0 } else { sel }
    }
}

/// A named point of a model (issue #180): a glTF empty (a hand socket, a
/// hinge, a pin) baked into the `MRKR` section. A game finds it with
/// [`Mesh::marker`] and puts it in the world with [`Mesh::marker_world`] or
/// [`Renderer::marker_world`](crate::Renderer::marker_world).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Marker<'a> {
    /// The empty's name in the source file.
    pub name: &'a str,
    /// The joint the marker follows (`None`: it is fixed in model space).
    pub joint: Option<usize>,
    /// The marker in its joint's space at the rest pose (in model space
    /// when `joint` is `None`).
    pub local: Mat34,
}

/// The markers of a mesh ([`Mesh::markers`]).
#[derive(Clone, Copy, Debug)]
pub struct Markers<'a> {
    rest: &'a [u8],
    left: usize,
}

impl<'a> Iterator for Markers<'a> {
    type Item = Marker<'a>;

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn next(&mut self) -> Option<Marker<'a>> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let (joint, name_len) = (self.rest[0], self.rest[1] as usize);
        let name = core::str::from_utf8(&self.rest[2..2 + name_len]).unwrap_or("");
        let at = 2 + name_len;
        let mut local = Mat34::IDENTITY;
        for (r, row) in local.m.iter_mut().enumerate() {
            for (c, cell) in row.iter_mut().enumerate() {
                *cell = rd_f32(self.rest, at + (r * 4 + c) * 4);
            }
        }
        self.rest = &self.rest[at + MARKER_MATRIX_BYTES..];
        Some(Marker {
            name,
            joint: (joint != MARKER_NO_JOINT).then_some(joint as usize),
            local,
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl ExactSizeIterator for Markers<'_> {}

#[derive(Clone, Copy, Debug)]
struct SkeletonLayout {
    joint_of_vertex: Span,
    joints: Span,
    joint_count: usize,
    clips: Span,
    clip_count: usize,
    compressed: bool,
    ik: crate::anim::ik::Chains,
    #[cfg(not(target_os = "none"))]
    helpers: Span,
}

/// A byte range of the blob.
#[derive(Clone, Copy, Debug)]
struct Span {
    at: usize,
    len: usize,
}

impl Span {
    /// `part` must be a sub-slice of `blob` (or empty).
    fn of(blob: &[u8], part: &[u8]) -> Span {
        if part.is_empty() {
            return Span { at: 0, len: 0 };
        }
        Span {
            at: part.as_ptr() as usize - blob.as_ptr() as usize,
            len: part.len(),
        }
    }

    fn get(self, blob: &[u8]) -> &[u8] {
        &blob[self.at..self.at + self.len]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MeshError {
    BadMagic,
    Truncated,
    /// A section is malformed (bad length, joint index out of range, ...).
    BadSection,
    /// More joints than this build holds ([`POSE_JOINTS`]).
    TooManyJoints,
    /// A console build met `SKW4` (four weights per vertex), which only the
    /// PC and the Web skin ([`MAX_SKIN_WEIGHTS`]).
    TooManyWeights,
    /// A triangle names a vertex past the vertex count (issue #68: the
    /// T&L indexes vertices straight from the index buffer).
    BadIndex,
}

#[inline]
fn rd_u32(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

#[inline]
fn rd_f32(d: &[u8], at: usize) -> f32 {
    f32::from_bits(rd_u32(d, at))
}

#[inline]
fn rd_vec3(d: &[u8], at: usize) -> Vec3 {
    Vec3::new(rd_f32(d, at), rd_f32(d, at + 4), rd_f32(d, at + 8))
}

#[inline(always)]
fn le_f32(b: [u8; 4]) -> f32 {
    f32::from_bits(u32::from_le_bytes(b))
}

/// A little-endian `f32 * 3` record (constant indices: no bounds checks).
#[inline(always)]
fn vec3_of(c: &[u8; 12]) -> Vec3 {
    Vec3::new(
        le_f32([c[0], c[1], c[2], c[3]]),
        le_f32([c[4], c[5], c[6], c[7]]),
        le_f32([c[8], c[9], c[10], c[11]]),
    )
}

#[inline]
fn rd_quat(d: &[u8], at: usize) -> Quat {
    Quat::new(
        rd_f32(d, at),
        rd_f32(d, at + 4),
        rd_f32(d, at + 8),
        rd_f32(d, at + 12),
    )
}

/// `(t, q, s)` sample at byte offset `at`.
#[inline]
fn rd_trs(d: &[u8], at: usize) -> (Vec3, Quat, Vec3) {
    (rd_vec3(d, at), rd_quat(d, at + 12), rd_vec3(d, at + 28))
}

/// Where a clip time falls: clip byte offset, bracketing frames, blend.
#[derive(Clone, Copy)]
struct ClipSample {
    at: usize,
    f0: usize,
    f1: usize,
    k: f32,
}

impl ClipSample {
    /// A sample that is no sample, with every field set: hot paths keep
    /// this and a flag rather than an `Option<ClipSample>`, whose unset
    /// payload LLVM may feed to the FPU before the `is_some` test (a
    /// denormal `k` traps on the VR4300: issue #136's N64 crash).
    const NONE: ClipSample = ClipSample {
        at: 0,
        f0: 0,
        f1: 0,
        k: 0.0,
    };
}

/// Interpolate two local transforms (rotations by normalized lerp — the
/// shortest arc, see [`Quat::nlerp`]).
#[inline]
fn lerp_trs(a: (Vec3, Quat, Vec3), b: (Vec3, Quat, Vec3), k: f32) -> (Vec3, Quat, Vec3) {
    (
        a.0 + (b.0 - a.0) * k,
        a.1.nlerp(b.1, k),
        a.2 + (b.2 - a.2) * k,
    )
}

/// Metadata of one baked clip.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ClipInfo {
    pub id: ClipId,
    pub fps: f32,
    pub frame_count: usize,
    pub looping: bool,
}

impl ClipInfo {
    /// Seconds from the first to the last frame.
    pub fn duration(&self) -> f32 {
        if self.frame_count > 1 && self.fps > 0.0 {
            (self.frame_count - 1) as f32 / self.fps
        } else {
            0.0
        }
    }
}

impl<'a> Mesh<'a> {
    pub fn from_tmdl(bytes: &'a [u8]) -> Result<Self, MeshError> {
        if bytes.len() < 12 || &bytes[0..4] != TMDL_MAGIC {
            return Err(MeshError::BadMagic);
        }
        let v = rd_u32(bytes, 4) as usize;
        let i = rd_u32(bytes, 8) as usize;
        // Checked: `usize` is 32 bits on the consoles, where a damaged
        // count would wrap these products into small, in-bounds lengths.
        let (Some(pos_len), Some(idx_len)) = (v.checked_mul(12), i.checked_mul(2)) else {
            return Err(MeshError::Truncated);
        };
        let nrm_len = pos_len;
        let col_len = v * 4;
        let end = pos_len
            .checked_mul(2)
            .and_then(|n| n.checked_add(12 + col_len))
            .and_then(|n| n.checked_add(idx_len));
        let Some(end) = end.filter(|&e| e <= bytes.len()) else {
            return Err(MeshError::Truncated);
        };
        let pos_at = 12;
        let nrm_at = pos_at + pos_len;
        let col_at = nrm_at + nrm_len;
        let idx_at = col_at + col_len;
        let mut mesh = Mesh {
            positions: bytes[pos_at..pos_at + pos_len].as_chunks().0,
            normals: bytes[nrm_at..nrm_at + nrm_len].as_chunks().0,
            colors: bytes[col_at..col_at + col_len].as_chunks().0,
            indices: bytes[idx_at..idx_at + idx_len].as_chunks().0,
            vertex_count: v,
            index_count: i,
            bounds: None,
            skeleton: None,
            uvs: None,
            texture: None,
            blend: None,
            wide: None,
            slots: None,
            submeshes: &[],
            markers: &[],
            joint_bounds: &[],
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            toon_attrs: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            toon_normals: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            surf: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            surf_palette: 0,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            march: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            uv2: None,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            flutter: None,
            #[cfg(not(target_os = "none"))]
            springs: &[],
            opaque: true,
            unit_normals: true,
            axis_normals: true,
            max_edge2: 0.0,
            edge_box: Vec3::ZERO,
        };
        // Every index names a vertex: the T&L reads `positions[index]`
        // with no check of its own.
        if mesh
            .indices
            .iter()
            .any(|&b| u16::from_le_bytes(b) as usize >= v)
        {
            return Err(MeshError::BadIndex);
        }
        mesh.opaque = mesh.colors.iter().all(|c| c[3] == 255);
        mesh.unit_normals = mesh.normals.iter().all(|n| {
            let n = vec3_of(n);
            (n.dot(n) - 1.0).abs() < 2e-3
        });
        mesh.axis_normals = mesh.normals.iter().all(|n| along_an_axis(vec3_of(n)));
        (mesh.max_edge2, mesh.edge_box) = mesh.longest_edge2();

        // Optional sections.
        let mut at = end;
        while bytes.len() >= at + 8 {
            let tag = &bytes[at..at + 4];
            let len = rd_u32(bytes, at + 4) as usize;
            let body_at = at + 8;
            if bytes.len() - body_at < len {
                return Err(MeshError::BadSection);
            }
            let body = &bytes[body_at..body_at + len];
            match tag {
                b"BNDS" if len >= 16 => {
                    mesh.bounds = Some((rd_vec3(body, 0), rd_f32(body, 12)));
                }
                b"SKEL" => mesh.skeleton = Some(Self::parse_skeleton(body, v)?),
                b"ANIM" => {
                    let Some(skel) = mesh.skeleton.as_mut() else {
                        return Err(MeshError::BadSection);
                    };
                    if len < 4 {
                        return Err(MeshError::BadSection);
                    }
                    let count = rd_u32(body, 0) as usize;
                    // Validate every clip's extent once, so lookups can
                    // index without bounds surprises.
                    let mut c_at = 4;
                    for _ in 0..count {
                        if body.len() < c_at + CLIP_HEADER {
                            return Err(MeshError::BadSection);
                        }
                        let frames = rd_u32(body, c_at + 8) as usize;
                        let size = frames
                            .checked_mul(skel.joint_count * SAMPLE_BYTES)
                            .and_then(|n| n.checked_add(CLIP_HEADER));
                        let Some(size) = size.filter(|&n| frames > 0 && n <= body.len() - c_at)
                        else {
                            return Err(MeshError::BadSection);
                        };
                        c_at += size;
                    }
                    skel.clips = &body[4..];
                    skel.clip_count = count;
                }
                b"ANMC" => {
                    let Some(skel) = mesh.skeleton.as_mut() else {
                        return Err(MeshError::BadSection);
                    };
                    if len < 4 {
                        return Err(MeshError::BadSection);
                    }
                    let count = rd_u32(body, 0) as usize;
                    let clips = &body[4..];
                    let mut c_at = 0;
                    for _ in 0..count {
                        if clips.len() < c_at + crate::anim::anmc::CLIP_HEADER {
                            return Err(MeshError::BadSection);
                        }
                        let (_, fps, frames, _, at, n) =
                            crate::anim::anmc::clip_header(clips, c_at);
                        if frames == 0
                            || frames > u16::MAX as usize
                            || !fps.is_finite()
                            || n > u16::MAX as usize
                            || clips.len() < at + n
                            || !crate::anim::anmc::check_body(
                                &clips[at..at + n],
                                skel.joint_count,
                                frames,
                            )
                        {
                            return Err(MeshError::BadSection);
                        }
                        c_at = at + n;
                    }
                    skel.clips = clips;
                    skel.clip_count = count;
                    skel.compressed = true;
                }
                b"IKCH" => {
                    let Some(skel) = mesh.skeleton.as_mut() else {
                        return Err(MeshError::BadSection);
                    };
                    let joints = skel.joints;
                    let parent = |j: usize| {
                        let p = rd_u32(joints, j * JOINT_BYTES) as i32;
                        (p >= 0 && (p as usize) < j).then_some(p as usize)
                    };
                    skel.ik = crate::anim::ik::Chains::parse(body, skel.joint_count, &parent)
                        .ok_or(MeshError::BadSection)?;
                }
                b"TXUV" => {
                    if len / 8 < v {
                        return Err(MeshError::BadSection);
                    }
                    mesh.uvs = Some(body[..v * 8].as_chunks().0);
                }
                b"TXID" if len >= 4 => mesh.texture = Some(SpriteId(rd_u32(body, 0))),
                b"SKW2" => {
                    let Some(skel) = mesh.skeleton else {
                        return Err(MeshError::BadSection);
                    };
                    if len / 2 < v
                        || body[..v * 2]
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .any(|&[j, _]| j as usize >= skel.joint_count)
                    {
                        return Err(MeshError::BadSection);
                    }
                    mesh.blend = Some(&body[..v * 2]);
                }
                b"SKW4" => {
                    // Four weights per vertex: the PC and the Web only. A
                    // console build refuses it, not skips it: drawing a
                    // wide model rigid would be a silent wrong picture.
                    if cfg!(any(target_os = "none", target_os = "horizon")) {
                        return Err(MeshError::TooManyWeights);
                    }
                    let Some(skel) = mesh.skeleton else {
                        return Err(MeshError::BadSection);
                    };
                    let Some(n) = v.checked_mul(6).filter(|&n| len >= n) else {
                        return Err(MeshError::BadSection);
                    };
                    let ok = body[..n].as_chunks::<6>().0.iter().all(|r| {
                        r[..3].iter().all(|&j| (j as usize) < skel.joint_count)
                            && r[3] as u32 + r[4] as u32 + r[5] as u32 <= 255
                    });
                    if !ok {
                        return Err(MeshError::BadSection);
                    }
                    mesh.wide = Some(&body[..n]);
                }
                b"SLOT" => {
                    if len < v || body[..v].iter().any(|&s| s > MAX_SLOT) {
                        return Err(MeshError::BadSection);
                    }
                    mesh.slots = Some(&body[..v]);
                }
                b"FLUT" => {
                    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
                    {
                        if len < v || body[..v].iter().any(|&f| f > 254) {
                            return Err(MeshError::BadSection);
                        }
                        mesh.flutter = Some(&body[..v]);
                    }
                }
                b"SUBM" => mesh.submeshes = mesh.parse_submeshes(body)?,
                b"MRKR" => {
                    if !Self::check_markers(body, mesh.joint_count()) {
                        return Err(MeshError::BadSection);
                    }
                    mesh.markers = body;
                }
                b"JBND" => {
                    if !Self::check_joint_bounds(body, mesh.joint_count()) {
                        return Err(MeshError::BadSection);
                    }
                    mesh.joint_bounds = body;
                }
                b"TOON" => {
                    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
                    {
                        if len < 4 {
                            return Err(MeshError::BadSection);
                        }
                        let flags = rd_u32(body, 0);
                        if flags & !crate::toon::TOON_FLAG_NORMALS != 0 {
                            return Err(MeshError::BadSection);
                        }
                        let attrs_bytes = v.checked_mul(2).ok_or(MeshError::BadSection)?;
                        let attrs_end = 4usize
                            .checked_add(attrs_bytes)
                            .ok_or(MeshError::BadSection)?;
                        if len < attrs_end {
                            return Err(MeshError::BadSection);
                        }
                        mesh.toon_attrs = Some(body[4..attrs_end].as_chunks().0);
                        if flags & crate::toon::TOON_FLAG_NORMALS != 0 {
                            let nrm_bytes = v.checked_mul(3).ok_or(MeshError::BadSection)?;
                            let nrm_end = attrs_end
                                .checked_add(nrm_bytes)
                                .ok_or(MeshError::BadSection)?;
                            if len < nrm_end {
                                return Err(MeshError::BadSection);
                            }
                            mesh.toon_normals = Some(body[attrs_end..nrm_end].as_chunks().0);
                        }
                    }
                }
                b"SURF" => {
                    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
                    {
                        let end = v
                            .checked_mul(4)
                            .and_then(|b| b.checked_add(8))
                            .ok_or(MeshError::BadSection)?;
                        if len < end || rd_u32(body, 0) != 0 {
                            return Err(MeshError::BadSection);
                        }
                        let surf: &[[u8; 4]] = body[8..end].as_chunks().0;
                        // A shader indexes the palette with it.
                        if surf
                            .iter()
                            .any(|s| s[0] as usize >= crate::palette::MAX_ENTRIES)
                        {
                            return Err(MeshError::BadSection);
                        }
                        mesh.surf = Some(surf);
                        mesh.surf_palette = rd_u32(body, 4);
                    }
                }
                b"RLFW" => {
                    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
                    {
                        if len < v {
                            return Err(MeshError::BadSection);
                        }
                        mesh.march = Some(&body[..v]);
                    }
                }
                b"UV2 " => {
                    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
                    {
                        if len < v * 8 {
                            return Err(MeshError::BadSection);
                        }
                        mesh.uv2 = Some(body[..v * 8].as_chunks().0);
                    }
                }
                b"HLPR" => {
                    #[cfg(not(target_os = "none"))]
                    {
                        let Some(skel) = mesh.skeleton.as_mut() else {
                            return Err(MeshError::BadSection);
                        };
                        if !crate::anim::helpers::check(body, skel.joint_count) {
                            return Err(MeshError::BadSection);
                        }
                        skel.helpers = body;
                    }
                }
                b"SPRG" => {
                    #[cfg(not(target_os = "none"))]
                    {
                        let Some(skel) = mesh.skeleton else {
                            return Err(MeshError::BadSection);
                        };
                        if crate::anim::SpringRig::parse(body, skel.joint_count).is_none() {
                            return Err(MeshError::BadSection);
                        }
                        mesh.springs = body;
                    }
                }
                _ => {} // unknown section: skip
            }
            at = body_at + len;
        }
        // A skinned mesh's spare words are its joints': it marches whole,
        // and no path reads a share (the bake writes none).
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if mesh.skeleton.is_some() {
            mesh.march = None;
        }
        // Four weights replace two.
        if mesh.wide.is_some() {
            mesh.blend = None;
        }
        Ok(mesh)
    }

    /// This mesh's layout inside `blob`, the bytes it was parsed from.
    pub fn layout(&self, blob: &[u8]) -> MeshLayout {
        let span = |part: &[u8]| Span::of(blob, part);
        MeshLayout {
            positions: span(self.positions.as_flattened()),
            normals: span(self.normals.as_flattened()),
            colors: span(self.colors.as_flattened()),
            indices: span(self.indices.as_flattened()),
            vertex_count: self.vertex_count,
            index_count: self.index_count,
            bounds: self.bounds,
            skeleton: self.skeleton.map(|k| SkeletonLayout {
                joint_of_vertex: span(k.joint_of_vertex),
                joints: span(k.joints),
                joint_count: k.joint_count,
                clips: span(k.clips),
                clip_count: k.clip_count,
                compressed: k.compressed,
                ik: k.ik,
                #[cfg(not(target_os = "none"))]
                helpers: span(k.helpers),
            }),
            uvs: self.uvs.map(|u| span(u.as_flattened())),
            texture: self.texture,
            blend: self.blend.map(span),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            wide: self.wide.map(span),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            toon_attrs: self.toon_attrs.map(|a| span(a.as_flattened())),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            toon_normals: self.toon_normals.map(|n| span(n.as_flattened())),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            surf: self.surf.map(|s| span(s.as_flattened())),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            surf_palette: self.surf_palette,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            march: self.march.map(span),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            uv2: self.uv2.map(|u| span(u.as_flattened())),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            flutter: self.flutter.map(span),
            slots: self.slots.map(span),
            submeshes: span(self.submeshes.as_flattened()),
            opaque: self.opaque,
            unit_normals: self.unit_normals,
            axis_normals: self.axis_normals,
            max_edge2: self.max_edge2,
            edge_box: self.edge_box,
        }
    }

    /// The mesh [`Mesh::from_tmdl`] parsed from `blob`, rebuilt from its
    /// [`MeshLayout`] without validating again: a draw's mesh for the cost
    /// of a few slice bounds checks. `blob` must be the bytes the layout was
    /// taken from (a shorter blob panics, a different one draws garbage).
    pub fn from_layout(blob: &'a [u8], l: &MeshLayout) -> Mesh<'a> {
        Mesh {
            positions: l.positions.get(blob).as_chunks().0,
            normals: l.normals.get(blob).as_chunks().0,
            colors: l.colors.get(blob).as_chunks().0,
            indices: l.indices.get(blob).as_chunks().0,
            vertex_count: l.vertex_count,
            index_count: l.index_count,
            bounds: l.bounds,
            skeleton: l.skeleton.map(|k| Skeleton {
                joint_of_vertex: k.joint_of_vertex.get(blob),
                joints: k.joints.get(blob),
                joint_count: k.joint_count,
                clips: k.clips.get(blob),
                clip_count: k.clip_count,
                compressed: k.compressed,
                ik: k.ik,
                #[cfg(not(target_os = "none"))]
                helpers: k.helpers.get(blob),
                poses: &[],
                cache: &[],
                #[cfg(not(target_os = "none"))]
                given: None,
            }),
            uvs: l.uvs.map(|u| u.get(blob).as_chunks().0),
            texture: l.texture,
            blend: l.blend.map(|b| b.get(blob)),
            wide: {
                #[cfg(not(any(target_os = "none", target_os = "horizon")))]
                let w = l.wide.map(|b| b.get(blob));
                #[cfg(any(target_os = "none", target_os = "horizon"))]
                let w = None;
                w
            },
            slots: l.slots.map(|s| s.get(blob)),
            submeshes: l.submeshes.get(blob).as_chunks().0,
            markers: &[],
            joint_bounds: &[],
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            toon_attrs: l.toon_attrs.map(|a| a.get(blob).as_chunks().0),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            toon_normals: l.toon_normals.map(|n| n.get(blob).as_chunks().0),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            surf: l.surf.map(|s| s.get(blob).as_chunks().0),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            surf_palette: l.surf_palette,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            march: l.march.map(|m| m.get(blob)),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            uv2: l.uv2.map(|u| u.get(blob).as_chunks().0),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            flutter: l.flutter.map(|f| f.get(blob)),
            #[cfg(not(target_os = "none"))]
            springs: &[],
            opaque: l.opaque,
            unit_normals: l.unit_normals,
            axis_normals: l.axis_normals,
            max_edge2: l.max_edge2,
            edge_box: l.edge_box,
        }
    }

    /// What is left of this mesh, `blob`'s, once a GPU holds its vertices
    /// (issue #287): the bytes to keep, in pieces handed to `keep` in order,
    /// and their layout. Every fact a draw is decided by is still there, and
    /// the skeleton, the clips, the submeshes, the markers and the joint
    /// boxes; the vertices, their weights and the triangles are not
    /// ([`MeshLayout::has_vertices`]: reading one panics). Not in a console
    /// build.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn without_vertices(&self, blob: &[u8], keep: &mut dyn FnMut(&[u8])) -> MeshLayout {
        let none = Span { at: 0, len: 0 };
        let mut end = 0;
        let mut span = |part: &[u8]| {
            keep(part);
            let at = end;
            end += part.len();
            Span {
                at,
                len: part.len(),
            }
        };
        let submeshes = span(self.submeshes.as_flattened());
        let skeleton = self.skeleton.map(|k| SkeletonLayout {
            joint_of_vertex: none,
            joints: span(k.joints),
            joint_count: k.joint_count,
            clips: span(k.clips),
            clip_count: k.clip_count,
            compressed: k.compressed,
            ik: k.ik,
            helpers: span(k.helpers),
        });
        // Where `with_markers` looks for them: after everything else.
        let named = (*self).with_markers(blob);
        for (tag, body) in [
            (b"MRKR", named.markers),
            (b"JBND", named.joint_bounds),
            (b"SPRG", named.springs),
        ] {
            if !body.is_empty() {
                keep(tag);
                keep(&(body.len() as u32).to_le_bytes());
                keep(body);
            }
        }
        MeshLayout {
            positions: none,
            normals: none,
            colors: none,
            indices: none,
            uvs: self.uvs.map(|_| none),
            blend: self.blend.map(|_| none),
            wide: self.wide.map(|_| none),
            toon_attrs: self.toon_attrs.map(|_| none),
            toon_normals: self.toon_normals.map(|_| none),
            surf: self.surf.map(|_| none),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            march: self.march.map(|_| none),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            uv2: self.uv2.map(|_| none),
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            flutter: self.flutter.map(|_| none),
            slots: self.slots.map(|_| none),
            submeshes,
            skeleton,
            ..self.layout(blob)
        }
    }

    /// This mesh with its markers, joint boxes and spring chains (`MRKR`,
    /// `JBND`, `SPRG`) read from `blob`, the bytes it was laid out from. [`MeshLayout`] keeps
    /// no span for them (a layout is held per model and per memo slot on
    /// the consoles, whose heap is tight; #216 took a field out for the
    /// same reason), so [`from_layout`](Self::from_layout) leaves both
    /// empty: this walks the section chain after the vertex and index
    /// arrays, a handful of 8-byte headers. The blob was validated when
    /// the layout was taken. Call it on the whole mesh, before
    /// [`with_submesh`](Self::with_submesh): the walk starts after the
    /// model's own index array, which a submesh's copy no longer has.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn with_markers(mut self, blob: &'a [u8]) -> Self {
        let mut at = 12 + self.vertex_count * 28 + self.index_count * 2;
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if self.positions.is_empty() && self.vertex_count > 0 {
            // (`without_vertices` keeps them after these.)
            at = self.submeshes.as_flattened().len()
                + self
                    .skeleton
                    .map_or(0, |k| k.joints.len() + k.clips.len() + k.helpers.len());
        }
        while blob.len() >= at + 8 {
            let len = rd_u32(blob, at + 4) as usize;
            let Some(body) = blob.get(at + 8..).and_then(|b| b.get(..len)) else {
                break;
            };
            match &blob[at..at + 4] {
                b"MRKR" => self.markers = body,
                b"JBND" => self.joint_bounds = body,
                #[cfg(not(target_os = "none"))]
                b"SPRG" => self.springs = body,
                _ => {}
            }
            at += 8 + len;
        }
        self
    }

    /// The longest edge of any triangle, squared, and the largest `|x|`,
    /// `|y|`, `|z|` of any edge (model units); indices
    /// past the vertices are skipped (the T&L never draws them).
    fn longest_edge2(&self) -> (f32, Vec3) {
        let mut best = 0.0f32;
        let mut bx = Vec3::ZERO;
        for t in self.indices.as_flattened().as_chunks::<6>().0 {
            let at = |k: usize| {
                let i = u16::from_le_bytes([t[2 * k], t[2 * k + 1]]) as usize;
                self.positions.get(i).map(vec3_of)
            };
            let (Some(a), Some(b), Some(c)) = (at(0), at(1), at(2)) else {
                continue;
            };
            for (p, q) in [(a, b), (b, c), (c, a)] {
                let d = p - q;
                best = best.max(d.dot(d));
                bx = Vec3::new(
                    bx.x.max(d.x.abs()),
                    bx.y.max(d.y.abs()),
                    bx.z.max(d.z.abs()),
                );
            }
        }
        (best, bx)
    }

    /// Every vertex color is opaque (alpha 255; checked at parse).
    pub fn opaque_colors(&self) -> bool {
        self.opaque
    }

    /// The longest edge squared ([`Mesh::longest_edge2`]) as checked at parse.
    pub fn max_edge2(&self) -> f32 {
        self.max_edge2
    }

    /// Validate a `SUBM` body against the index array and the colors:
    /// ranges in bounds, whole triangles, ascending and disjoint, a sound
    /// sphere, and the `opaque` bit the colors say.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn parse_submeshes(&self, body: &'a [u8]) -> Result<&'a [[u8; SUBMESH_BYTES]], MeshError> {
        if body.len() < 4 {
            return Err(MeshError::BadSection);
        }
        let count = rd_u32(body, 0) as usize;
        let Some(end) = count
            .checked_mul(SUBMESH_BYTES)
            .and_then(|n| n.checked_add(4))
            .filter(|&e| (1..=MAX_SUBMESHES).contains(&count) && e <= body.len())
        else {
            return Err(MeshError::BadSection);
        };
        let records: &[[u8; SUBMESH_BYTES]] = body[4..end].as_chunks().0;
        let mut next = 0usize;
        for r in records {
            let at = |k: usize| rd_u32(r, k * 4);
            let (first, n) = (at(0) as usize, at(1) as usize);
            let stop = first.checked_add(n);
            if n == 0
                || first % 3 != 0
                || n % 3 != 0
                || first < next
                || stop.is_none_or(|e| e > self.index_count)
            {
                return Err(MeshError::BadSection);
            }
            next = first + n;
            let sphere = [rd_f32(r, 20), rd_f32(r, 24), rd_f32(r, 28), rd_f32(r, 32)];
            if sphere.iter().any(|f| !f.is_finite()) || sphere[3] < 0.0 {
                return Err(MeshError::BadSection);
            }
            let opaque = self.indices[first..next]
                .iter()
                .all(|&b| self.colors[u16::from_le_bytes(b) as usize][3] == 255);
            if at(4) != opaque as u32 {
                return Err(MeshError::BadSection);
            }
        }
        Ok(records)
    }

    /// Submeshes this model has: 0 without a `SUBM` section (the whole mesh
    /// is the one submesh, [`Mesh::submesh_draws`] is 1), else 1 to
    /// [`MAX_SUBMESHES`].
    #[inline]
    pub fn submesh_count(&self) -> usize {
        self.submeshes.len()
    }

    /// Submesh `i` (0-based), when the model has a `SUBM` section and `i`
    /// is one of its submeshes.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn submesh(&self, i: usize) -> Option<Submesh> {
        let r = self.submeshes.get(i)?;
        let at = |k: usize| rd_u32(r, k * 4);
        Some(Submesh {
            first_index: at(0),
            index_count: at(1),
            texture: Some(at(2)).filter(|&t| t != 0).map(SpriteId),
            material: at(3),
            opaque: at(4) & 1 != 0,
            bounds: (rd_vec3(r, 20), rd_f32(r, 32)),
        })
    }

    /// How many draws a [`ModelParams::submesh`] of 0 makes of this mesh:
    /// one per submesh, or 1 for a model without the section. A backend
    /// that draws more than one loops over this and draws submesh
    /// [`ModelParams::only_submesh`]`(i)` each time.
    #[inline]
    pub fn submesh_draws(&self) -> usize {
        self.submeshes.len().max(1)
    }

    /// The vertex colors, one per vertex.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn colors(&self) -> &'a [[u8; 4]] {
        self.colors
    }

    /// This mesh as [`ModelParams::submesh`] `sel` selects it: `0` is the
    /// mesh itself; `n` ≥ 1 is submesh `n - 1` alone, with its own indices,
    /// default texture, bounds and opacity (the vertices stay shared, so
    /// nothing is copied). A model without `SUBM` has one submesh, the whole
    /// mesh; any `sel` past the submeshes selects **nothing** (no triangles),
    /// so a scene with more materials than a model has submeshes draws the
    /// extra ones as empty, never as a second copy of the mesh.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn with_submesh(self, sel: u8) -> Mesh<'a> {
        if sel == 0 {
            return self;
        }
        let i = sel as usize - 1;
        match self.submesh(i) {
            Some(s) => {
                let first = s.first_index as usize;
                let n = s.index_count as usize;
                #[cfg(any(target_os = "none", target_os = "horizon"))]
                let indices = &self.indices[first..first + n];
                // (A mesh `without_vertices` has none.)
                #[cfg(not(any(target_os = "none", target_os = "horizon")))]
                let indices = self.indices.get(first..first + n).unwrap_or(&[]);
                Mesh {
                    indices,
                    index_count: n,
                    texture: s.texture.or(self.texture),
                    bounds: Some(s.bounds),
                    opaque: s.opaque,
                    ..self
                }
            }
            None if self.submeshes.is_empty() && i == 0 => self,
            None => Mesh {
                indices: &[],
                index_count: 0,
                ..self
            },
        }
    }

    fn parse_skeleton(body: &'a [u8], v: usize) -> Result<Skeleton<'a>, MeshError> {
        if body.len() < 4 {
            return Err(MeshError::BadSection);
        }
        let j = rd_u32(body, 0) as usize;
        if j == 0 {
            return Err(MeshError::BadSection);
        }
        if j > POSE_JOINTS {
            return Err(MeshError::TooManyJoints);
        }
        let joints_at = 4 + v;
        if body.len() < joints_at || body.len() - joints_at < j * JOINT_BYTES {
            return Err(MeshError::BadSection);
        }
        let joint_of_vertex = &body[4..4 + v];
        if joint_of_vertex.iter().any(|&k| k as usize >= j) {
            return Err(MeshError::BadSection);
        }
        Ok(Skeleton {
            joint_of_vertex,
            joints: &body[joints_at..joints_at + j * JOINT_BYTES],
            joint_count: j,
            clips: &[],
            clip_count: 0,
            compressed: false,
            ik: crate::anim::ik::Chains::default(),
            #[cfg(not(target_os = "none"))]
            helpers: &[],
            poses: &[],
            cache: &[],
            #[cfg(not(target_os = "none"))]
            given: None,
        })
    }

    #[inline]
    pub fn position(&self, i: usize) -> Vec3 {
        vec3_of(&self.positions[i])
    }

    /// Texture coordinate of vertex `i` (zero when the mesh has no UVs).
    #[inline]
    pub fn uv(&self, i: usize) -> Vec2 {
        match self.uvs {
            Some(uv) => {
                let c = &uv[i];
                Vec2::new(
                    le_f32([c[0], c[1], c[2], c[3]]),
                    le_f32([c[4], c[5], c[6], c[7]]),
                )
            }
            None => Vec2::ZERO,
        }
    }

    pub fn has_uvs(&self) -> bool {
        self.uvs.is_some()
    }

    /// The baked default texture (`TXID`).
    pub fn default_texture(&self) -> Option<SpriteId> {
        self.texture
    }

    /// Texture a draw of this mesh samples: the per-draw override, else the
    /// baked default — `None` for meshes without UVs.
    pub fn texture_for(&self, params: &ModelParams) -> Option<SpriteId> {
        self.uvs?;
        params.texture.or(self.texture)
    }

    #[inline]
    pub fn normal(&self, i: usize) -> Vec3 {
        vec3_of(&self.normals[i])
    }

    #[inline]
    pub fn color(&self, i: usize) -> Color {
        let [r, g, b, a] = self.colors[i];
        Color::rgba(r, g, b, a)
    }

    /// This mesh with `colors` (RGBA, one per vertex) in place of its own.
    /// `None` when there are fewer than [`vertex_count`](Self::vertex_count)
    /// or their alphas aren't the mesh's own (its opacity was read from
    /// them). The PC's CPU T&L whitens a mesh whose colors are the weights
    /// of its surface layers ([`crate::SurfaceLayers::vertex_weights`]).
    pub fn with_colors<'b>(self, colors: &'b [[u8; 4]]) -> Option<Mesh<'b>>
    where
        'a: 'b,
    {
        let same = colors.len() == self.colors.len()
            && colors.iter().zip(self.colors).all(|(a, b)| a[3] == b[3]);
        same.then_some(Mesh { colors, ..self })
    }

    /// This mesh with its vertices at `positions` (three little-endian `f32`
    /// each, as the blob has them), none farther than `reach` from its own.
    /// `None` when they are not one per vertex.
    pub fn with_positions<'b>(self, positions: &'b [[u8; 12]], reach: f32) -> Option<Mesh<'b>>
    where
        'a: 'b,
    {
        (positions.len() == self.positions.len()).then_some(Mesh {
            positions,
            ..self.reaching(reach)
        })
    }

    /// Whether a draw with `matrix` needs its normals along the inverse
    /// transpose ([`Mat34::transform_normal`]): the matrix scales unevenly or
    /// shears, and the normals aren't all along the axes of an unsheared one
    /// (a stretched box, whose normals the matrix itself turns right).
    pub fn skewed_by(&self, matrix: &Mat34) -> bool {
        !(matrix.is_uniform() || self.axis_normals && matrix.is_orthogonal())
    }

    /// This mesh, without its skeleton, with its vertices at `positions` and
    /// `normals` (three little-endian `f32` each) and inside the sphere
    /// `bounds`. `None` when they are not one per vertex. The PC's CPU T&L
    /// draws a stretched or mirrored mesh from where its vertices are in the
    /// world.
    pub fn with_geometry<'b>(
        self,
        positions: &'b [[u8; 12]],
        normals: &'b [[u8; 12]],
        bounds: Option<(Vec3, f32)>,
    ) -> Option<Mesh<'b>>
    where
        'a: 'b,
    {
        let n = self.positions.len();
        (positions.len() == n && normals.len() == n).then_some(Mesh {
            positions,
            normals,
            bounds,
            skeleton: None,
            blend: None,
            wide: None,
            unit_normals: false,
            axis_normals: false,
            ..self
        })
    }

    /// This mesh with its triangles' corners named by `indices` (little-endian)
    /// in place of its own: the same triangles wound the other way. `None`
    /// when they are not as many or one names no vertex.
    pub fn with_indices<'b>(self, indices: &'b [[u8; 2]]) -> Option<Mesh<'b>>
    where
        'a: 'b,
    {
        let fits = indices.len() == self.indices.len()
            && indices
                .iter()
                .all(|&i| (u16::from_le_bytes(i) as usize) < self.positions.len());
        fits.then_some(Mesh { indices, ..self })
    }

    /// This mesh with a bounding sphere `by` larger: what draws it moves its
    /// vertices up to that far.
    pub fn reaching(self, by: f32) -> Mesh<'a> {
        Mesh {
            bounds: self.bounds.map(|(c, r)| (c, r + by)),
            ..self
        }
    }

    /// This mesh drawn as if its vertices were opaque: a painted liquid's
    /// alpha ([`crate::LiquidVertex::cut`]) is no opacity.
    pub fn as_opaque(self) -> Mesh<'a> {
        Mesh {
            opaque: true,
            ..self
        }
    }

    /// [`as_opaque`](Self::as_opaque) with `colors` in place of its own:
    /// `None` when they are not one per vertex, all of alpha 255.
    pub fn with_opaque_colors<'b>(self, colors: &'b [[u8; 4]]) -> Option<Mesh<'b>>
    where
        'a: 'b,
    {
        let whole = colors.len() == self.colors.len() && colors.iter().all(|c| c[3] == 255);
        whole.then_some(Mesh {
            colors,
            opaque: true,
            ..self
        })
    }

    /// Color slot of vertex `i` (`SLOT`, 0..=[`MAX_SLOT`]); 0 when the mesh
    /// has no slots.
    #[inline]
    pub fn slot(&self, i: usize) -> u8 {
        self.slots.map_or(0, |s| s[i])
    }

    /// How much vertex `i` shakes in the wind (`FLUT`, 0..=254); `None`
    /// when the mesh has no mask, and on the consoles, which don't sway.
    #[inline]
    pub fn flutter(&self, i: usize) -> Option<u8> {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            self.flutter.map(|f| f[i])
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            let _ = i;
            None
        }
    }

    /// Color slots present (`SLOT`): [`ModelParams::palette`] recolors
    /// this mesh.
    pub fn has_slots(&self) -> bool {
        self.slots.is_some()
    }

    /// Per-vertex toon attributes (`TOON` section) present.
    pub fn has_toon(&self) -> bool {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            self.toon_attrs.is_some()
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            false
        }
    }

    /// Per-vertex surface values (`SURF` section: the model names a
    /// surface palette, issue #367) present. Never on a console.
    pub fn has_surf(&self) -> bool {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            self.surf.is_some()
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            false
        }
    }

    /// The palette the surface values index ([`crate::PaletteId`] of its
    /// logical path), which a material's palette must be; `None` without
    /// `SURF`.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn surf_palette(&self) -> Option<crate::palette::PaletteId> {
        self.surf
            .map(|_| crate::palette::PaletteId(self.surf_palette))
    }

    /// Vertex `i`'s surface values `[entry, dirt, occlusion, free]`: which
    /// surface of the palette it is (0..=15), how much dirt, how open it is
    /// (255: not occluded) and one value for the game.
    #[inline]
    pub fn surf(&self, i: usize) -> Option<[u8; 4]> {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            self.surf.map(|s| s[i])
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            let _ = i;
            None
        }
    }

    /// Welded smooth outline normals (`TOON` section, `outline_normals = true`)
    /// present.
    pub fn has_toon_normals(&self) -> bool {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            self.toon_normals.is_some()
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            false
        }
    }

    /// What of a parallax's depth the march draws at vertex `i` (`RLFW`,
    /// `relief_edges`): 255 all of it, which is every vertex of a mesh
    /// without the section.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    #[inline]
    pub fn march_weight(&self, i: usize) -> u8 {
        self.march.map_or(255, |m| m[i])
    }

    /// Whether some vertex leaves part of a parallax's depth to its place
    /// (`RLFW`).
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn has_march_weights(&self) -> bool {
        self.march.is_some()
    }

    /// Vertex `i`'s second texture coordinate (`UV2 `), `None` without one.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    #[inline]
    pub fn uv2(&self, i: usize) -> Option<Vec2> {
        let c = &self.uv2?[i];
        let at = |b: usize| le_f32([c[b], c[b + 1], c[b + 2], c[b + 3]]);
        Some(Vec2::new(at(0), at(4)))
    }

    /// Per-vertex ramp threshold bias byte (`128` = no shift; `0` = always
    /// shaded; `255` = always lit). Returns `128` without a `TOON` section.
    #[inline]
    pub fn ramp_bias_byte(&self, i: usize) -> u8 {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            self.toon_attrs.map_or(128, |a| a[i][0])
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            let _ = i;
            128
        }
    }

    /// Per-vertex outline width byte (`255` = full width; `0` = none at eyes
    /// and mouth). Returns `255` without a `TOON` section.
    #[inline]
    pub fn line_width_byte(&self, i: usize) -> u8 {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            self.toon_attrs.map_or(255, |a| a[i][1])
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            let _ = i;
            255
        }
    }

    /// Raw snorm `[i8; 3]` smooth normal for vertex `i`, if baked.
    #[inline]
    pub fn outline_normal_raw(&self, i: usize) -> Option<[i8; 3]> {
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            self.toon_normals
                .map(|n| [n[i][0] as i8, n[i][1] as i8, n[i][2] as i8])
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            let _ = i;
            None
        }
    }

    /// Unit smooth normal for vertex `i` (`TOON` smooth normals when baked,
    /// falling back to the vertex's own normal).
    #[inline]
    pub fn outline_normal(&self, i: usize) -> Vec3 {
        match self.outline_normal_raw(i) {
            Some(raw) => crate::toon::decode_smooth_normal(raw, self.normal(i)),
            None => self.normal(i),
        }
    }

    /// The color slots (1..=[`MAX_SLOT`]) its vertices use, as bits
    /// (`1 << slot`; slot 0, the baked color, is left out).
    pub fn slots_used(&self) -> u8 {
        self.slots.map_or(0, |s| {
            s.iter()
                .filter(|&&v| v > 0 && v <= MAX_SLOT)
                .fold(0, |m, &v| m | 1 << v)
        })
    }

    #[inline]
    pub fn index(&self, i: usize) -> u16 {
        u16::from_le_bytes(self.indices[i])
    }

    /// Model-space bounding sphere `(center, radius)`, when baked.
    /// Bind-pose bounding box `(min, max)` in model space (`None` for an
    /// empty mesh). Walks every vertex — a tool/load-time query.
    pub fn aabb(&self) -> Option<(Vec3, Vec3)> {
        if self.vertex_count == 0 {
            return None;
        }
        let mut min = self.position(0);
        let mut max = min;
        for i in 1..self.vertex_count {
            let p = self.position(i);
            min = Vec3::new(min.x.min(p.x), min.y.min(p.y), min.z.min(p.z));
            max = Vec3::new(max.x.max(p.x), max.y.max(p.y), max.z.max(p.z));
        }
        Some((min, max))
    }

    pub fn bounds(&self) -> Option<(Vec3, f32)> {
        self.bounds
    }

    /// This mesh without its bounding sphere: [`tessellate_with`] then
    /// skips its whole-mesh cull (a draw whose matrix stretches the sphere
    /// past what that test assumes, a planar shadow's, culls itself).
    pub fn without_bounds(self) -> Mesh<'a> {
        Mesh {
            bounds: None,
            ..self
        }
    }

    /// This mesh posing [`AnimRef::pose`] slots from `poses` (the
    /// renderer's table this frame, [`Renderer::push_pose`](crate::Renderer::push_pose)).
    /// Every backend attaches its table where it builds a mesh to draw, so
    /// the CPU T&L, the RSP plan and the GPU paths pose the same joints.
    #[inline]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn with_poses(mut self, poses: &'a [crate::anim::AnimPose]) -> Mesh<'a> {
        if let Some(s) = &mut self.skeleton {
            s.poses = poses;
        }
        self
    }

    /// This mesh reading the renderer's [`PoseCache`] (its
    /// [`entries`](PoseCache::entries)): layered poses take their inertial
    /// offsets and additive references from it where
    /// [`PoseCache::prepare`] stored them, and sample the clips otherwise
    /// (bit for bit the same pose either way).
    #[inline]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn with_pose_cache(mut self, entries: &'a [PoseCacheEntry]) -> Mesh<'a> {
        if let Some(s) = &mut self.skeleton {
            s.cache = entries;
        }
        self
    }

    /// This mesh posed by `joints`, one model-space matrix per joint (what
    /// [`pose_world`](Self::pose_world) then answers, whatever `anim`), with
    /// `sphere` as its bounds: the baked ones are another pose's. The mesh as
    /// it was without a skeleton, or when the counts differ. Call it after
    /// [`with_submesh`](Self::with_submesh), whose bounds it replaces.
    #[cfg(not(target_os = "none"))]
    pub fn with_joints(mut self, joints: &'a [Mat34], sphere: (Vec3, f32)) -> Mesh<'a> {
        if let Some(s) = &mut self.skeleton
            && s.joint_count == joints.len()
        {
            s.given = Some(joints);
            self.bounds = Some(sphere);
        }
        self
    }

    /// Per joint, the box of the vertices it moves (with any weight), in the
    /// joint's own space at the bind pose; `None` for a joint that moves
    /// none. [`posed_sphere`] of it bounds the mesh in any pose. Walks every
    /// vertex: once per model.
    #[cfg(not(target_os = "none"))]
    pub fn joint_reach(&self, out: &mut [Option<(Vec3, Vec3)>]) -> usize {
        let Some(skel) = self.skeleton else {
            return 0;
        };
        let n = skel.joint_count.min(out.len());
        out[..n].fill(None);
        for i in 0..self.vertex_count {
            let p = self.position(i);
            for (j, w) in self.influences(i) {
                if w == 0.0 || j >= n {
                    continue;
                }
                let q = Self::inverse_bind(&skel, j).transform_point(p);
                let (lo, hi) = out[j].unwrap_or((q, q));
                out[j] = Some((
                    Vec3::new(lo.x.min(q.x), lo.y.min(q.y), lo.z.min(q.z)),
                    Vec3::new(hi.x.max(q.x), hi.y.max(q.y), hi.z.max(q.z)),
                ));
            }
        }
        n
    }

    /// Joint `j`'s inverse bind matrix, as baked.
    #[cfg(not(target_os = "none"))]
    fn inverse_bind(skel: &Skeleton, j: usize) -> Mat34 {
        let at = j * JOINT_BYTES + 4;
        let mut inv = Mat34::IDENTITY;
        for (k, cell) in inv.m.as_flattened_mut().iter_mut().enumerate() {
            *cell = rd_f32(skel.joints, at + k * 4);
        }
        inv
    }

    /// The layered pose an `AnimRef` points at in this mesh's table.
    #[inline]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn layered(&self, anim: Option<AnimRef>) -> Option<&'a crate::anim::AnimPose> {
        let slot = anim?.pose as usize;
        let skel = self.skeleton?;
        if slot == 0 {
            return None;
        }
        skel.poses.get(slot - 1)
    }

    /// Joints of the rigid skeleton (0 = static mesh).
    pub fn joint_count(&self) -> usize {
        self.skeleton.map_or(0, |s| s.joint_count)
    }

    /// Number of baked animation clips.
    pub fn clip_count(&self) -> usize {
        self.skeleton.map_or(0, |s| s.clip_count)
    }

    /// Byte offset of clip `n` inside the clips area.
    fn clip_offset(skel: &Skeleton, n: usize) -> usize {
        let mut at = 0;
        for _ in 0..n {
            at += Self::clip_size(skel, at);
        }
        at
    }

    /// Bytes of the clip at `at` (header included), `ANIM` or `ANMC`.
    #[inline]
    fn clip_size(skel: &Skeleton, at: usize) -> usize {
        if skel.compressed {
            crate::anim::anmc::CLIP_HEADER + rd_u32(skel.clips, at + 16) as usize
        } else {
            let frames = rd_u32(skel.clips, at + 8) as usize;
            CLIP_HEADER + frames * skel.joint_count * SAMPLE_BYTES
        }
    }

    /// Whether the clips are compressed (`ANMC`).
    pub fn compressed_clips(&self) -> bool {
        self.skeleton.is_some_and(|s| s.compressed)
    }

    /// Metadata of clip `n` (`n < clip_count()`).
    pub fn clip(&self, n: usize) -> Option<ClipInfo> {
        let skel = self.skeleton?;
        if n >= skel.clip_count {
            return None;
        }
        let at = Self::clip_offset(&skel, n);
        Some(ClipInfo {
            id: ClipId(rd_u32(skel.clips, at)),
            fps: rd_f32(skel.clips, at + 4),
            frame_count: rd_u32(skel.clips, at + 8) as usize,
            looping: rd_u32(skel.clips, at + 12) & 1 != 0,
        })
    }

    /// Find a clip by id.
    pub fn find_clip(&self, id: ClipId) -> Option<ClipInfo> {
        (0..self.clip_count())
            .filter_map(|n| self.clip(n))
            .find(|c| c.id == id)
    }

    /// Skinning matrices for `anim` (bind pose when `None` or the clip is
    /// unknown): `out[j]` maps a bind-pose model-space vertex of joint `j`
    /// to its posed model-space position. Returns the joint count (0 for a
    /// static mesh, leaving `out` untouched).
    ///
    /// `out` holds at least [`joint_count`](Self::joint_count) matrices
    /// ([`MAX_JOINTS`] on a console; [`POSE_JOINTS`] fits any mesh this
    /// build parses); a shorter one panics.
    pub fn pose(&self, anim: Option<AnimRef>, out: &mut [Mat34]) -> usize {
        let Some(skel) = self.skeleton else {
            return 0;
        };
        let j_count = self.pose_world(anim, out);
        // Skin = world * inverse bind.
        for (j, m) in out.iter_mut().enumerate().take(j_count) {
            let jat = j * JOINT_BYTES + 4;
            let mut inv = Mat34::IDENTITY;
            for (r, row) in inv.m.iter_mut().enumerate() {
                for (c, cell) in row.iter_mut().enumerate() {
                    *cell = rd_f32(skel.joints, jat + (r * 4 + c) * 4);
                }
            }
            *m = m.mul(&inv);
        }
        j_count
    }

    /// Each joint's model-space matrix for `anim` (the rest pose when `None`),
    /// foot IK applied: where the joints are, not the skinning matrices
    /// [`pose`](Self::pose) makes of them (an ankle's position is `out[foot]`'s
    /// translation). Returns the joint count.
    pub fn pose_world(&self, anim: Option<AnimRef>, out: &mut [Mat34]) -> usize {
        let Some(skel) = self.skeleton else {
            return 0;
        };
        assert!(
            out.len() >= skel.joint_count,
            "pose buffer of {} matrices for a mesh of {} joints",
            out.len(),
            skel.joint_count
        );
        #[cfg(not(target_os = "none"))]
        if let Some(given) = skel.given {
            out[..given.len()].copy_from_slice(given);
            return given.len();
        }
        if let Some(p) = self.layered(anim) {
            return Self::pose_world_layered(&skel, p, out);
        }
        let j_count = skel.joint_count;

        // Locate the clip(s) and the two frames of each to interpolate.
        let main = anim.and_then(|a| Self::locate(&skel, a.clip, a.time));
        let second = |b: Option<crate::render::AnimBlend>| {
            b.filter(|_| main.is_some()).and_then(|b| {
                let w = b.weight.clamp(0.0, 1.0);
                Self::locate(&skel, b.clip, b.time).map(|s| (s, w))
            })
        };
        let blend = second(anim.and_then(|a| a.blend));
        let over = second(anim.map(|a| a.over).filter(|o| o.weight > 0.0));

        // Compressed clips: each joint's track offset, once per clip.
        let mut offs = [[0u16; POSE_JOINTS]; 3];
        if skel.compressed {
            Self::offsets_of(&skel, main, &mut offs[0]);
            Self::offsets_of(&skel, blend.map(|b| b.0), &mut offs[1]);
            Self::offsets_of(&skel, over.map(|o| o.0), &mut offs[2]);
        }
        // Set values and flags from here on (`ClipSample::NONE`).
        let (m, has_m) = (main.unwrap_or(ClipSample::NONE), main.is_some());
        let unpack = |x: Option<(ClipSample, f32)>| match x {
            Some((c, w)) => (c, w, true),
            None => (ClipSample::NONE, 0.0, false),
        };
        let (b, bw, has_b) = unpack(blend);
        let (o, ow, has_o) = unpack(over);

        // World (model-space) matrix per joint; parents precede children.
        for j in 0..j_count {
            let jat = j * JOINT_BYTES;
            let (t, q, s) = if has_m {
                let a = Self::sample_any(&skel, m, j, &offs[0]);
                let a = if has_b {
                    lerp_trs(a, Self::sample_any(&skel, b, j, &offs[1]), bw)
                } else {
                    a
                };
                if has_o {
                    lerp_trs(a, Self::sample_any(&skel, o, j, &offs[2]), ow)
                } else {
                    a
                }
            } else {
                rd_trs(skel.joints, jat + 4 + 48)
            };
            let local = Mat34::from_trs(t, q, s);
            let parent = rd_u32(skel.joints, jat) as i32;
            out[j] = if parent >= 0 && (parent as usize) < j {
                out[parent as usize].mul(&local)
            } else {
                local
            };
        }
        // Foot IK: only a pose that asks for it, only a model with chains.
        if let Some(a) = anim
            && !a.ik.is_none()
            && skel.ik.legs > 0
            && main.is_some()
        {
            let joints = skel.joints;
            let parent = |j: usize| {
                let p = rd_u32(joints, j * JOINT_BYTES) as i32;
                (p >= 0 && (p as usize) < j).then_some(p as usize)
            };
            crate::anim::ik::solve(out, j_count, &parent, &skel.ik, a.ik);
        }
        #[cfg(not(target_os = "none"))]
        if !skel.helpers.is_empty() {
            crate::anim::helpers::solve(out, skel.joints, j_count, skel.helpers);
        }
        j_count
    }

    /// [`pose_world`](Self::pose_world) for a layered pose (issue #112):
    /// per joint, each layer's samples blended by weight (rotations summed
    /// on one hemisphere and normalized), an inertialized offset added, the
    /// layers over the base by mask (override: lerp; additive: the clip's
    /// motion from its first frame), then foot IK and slopes. Out of line:
    /// only layered draws pay for it.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn pose_world_layered(
        skel: &Skeleton,
        pose: &crate::anim::AnimPose,
        out: &mut [Mat34],
    ) -> usize {
        use crate::anim::{LayerMode, SampleRole};
        let j_count = skel.joint_count;
        let samples = pose.samples();
        let layers = pose.layers();
        let at = pose_cache::Located::of(skel, pose);
        let cached = pose_cache::Cached::find(skel, pose, &at);
        let blend = |j: usize, l: usize, role: SampleRole, at_ref: bool| {
            if at_ref {
                Self::blend_role(
                    skel,
                    samples,
                    &at.refs,
                    &at.offs,
                    Some(&cached.first),
                    j,
                    l,
                    role,
                )
            } else {
                Self::blend_role(skel, samples, &at.loc, &at.offs, None, j, l, role)
            }
        };
        for j in 0..j_count {
            let jat = j * JOINT_BYTES;
            let mut cur = rd_trs(skel.joints, jat + 4 + 48);
            for (l, layer) in layers.iter().enumerate() {
                if l > 0 && (!layer.mask.has(j) || layer.weight <= 0.0) {
                    continue;
                }
                let Some(mut v) = blend(j, l, SampleRole::Pose, false) else {
                    continue;
                };
                // Inertialization: the offset from where the source was to
                // where the destination started (stored once by the
                // renderer's cache, else sampled), decaying.
                let offset = if layer.decay <= 0.0 {
                    None
                } else if let Some(e) = cached.inertial[l] {
                    e.get(j)
                } else if let (Some(f), Some(t)) = (
                    blend(j, l, SampleRole::From, false),
                    blend(j, l, SampleRole::To, false),
                ) {
                    Some((f.0 - t.0, f.1 * t.1.conjugate(), f.2 - t.2))
                } else {
                    None
                };
                if let Some(o) = offset {
                    let d = layer.decay.min(1.0);
                    let off = Quat::IDENTITY.nlerp(o.1, d);
                    v = (v.0 + o.0 * d, (off * v.1).normalized(), v.2 + o.2 * d);
                }
                if l == 0 {
                    cur = v;
                    continue;
                }
                let w = layer.weight.min(1.0);
                cur = match layer.mode {
                    LayerMode::Override => lerp_trs(cur, v, w),
                    LayerMode::Additive => match blend(j, l, SampleRole::Pose, true) {
                        Some(r) => {
                            let dq = Quat::IDENTITY.nlerp(r.1.conjugate() * v.1, w);
                            (
                                cur.0 + (v.0 - r.0) * w,
                                (cur.1 * dq).normalized(),
                                cur.2 + (v.2 - r.2) * w,
                            )
                        }
                        None => cur,
                    },
                };
            }
            let local = Mat34::from_trs(cur.0, cur.1, cur.2);
            let parent = rd_u32(skel.joints, jat) as i32;
            out[j] = if parent >= 0 && (parent as usize) < j {
                out[parent as usize].mul(&local)
            } else {
                local
            };
        }
        if skel.ik.legs > 0 && (!pose.ik.is_none() || !pose.slope.is_flat()) {
            let joints = skel.joints;
            let parent = |j: usize| {
                let p = rd_u32(joints, j * JOINT_BYTES) as i32;
                (p >= 0 && (p as usize) < j).then_some(p as usize)
            };
            if !pose.ik.is_none() {
                crate::anim::ik::solve(out, j_count, &parent, &skel.ik, pose.ik);
            }
            if !pose.slope.is_flat() {
                crate::anim::ik::align_feet(out, j_count, &parent, &skel.ik, pose.slope);
            }
        }
        #[cfg(not(target_os = "none"))]
        if !skel.helpers.is_empty() {
            crate::anim::helpers::solve(out, skel.joints, j_count, skel.helpers);
        }
        j_count
    }

    /// Joint `j`'s parent (`None`: a root, or no such joint). Tools (the
    /// editor's mask picker draws the skeleton).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn joint_parent(&self, j: usize) -> Option<usize> {
        let skel = self.skeleton?;
        if j >= skel.joint_count {
            return None;
        }
        let p = rd_u32(skel.joints, j * JOINT_BYTES) as i32;
        (p >= 0 && (p as usize) < j).then_some(p as usize)
    }

    /// Is `body` a well-formed `MRKR` section for a skeleton of `joints`
    /// joints: every record in bounds, UTF-8 names within
    /// [`MAX_MARKER_NAME`], a joint that exists (or [`MARKER_NO_JOINT`]),
    /// finite matrices, and nothing after the last record.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn check_markers(body: &[u8], joints: usize) -> bool {
        if body.len() < 4 {
            return false;
        }
        let count = rd_u32(body, 0) as usize;
        if count > MAX_MARKERS {
            return false;
        }
        let mut at = 4;
        for _ in 0..count {
            if body.len() < at + 2 {
                return false;
            }
            let (joint, name_len) = (body[at], body[at + 1] as usize);
            let end = at + 2 + name_len + MARKER_MATRIX_BYTES;
            if name_len > MAX_MARKER_NAME
                || body.len() < end
                || (joint != MARKER_NO_JOINT && joint as usize >= joints)
                || core::str::from_utf8(&body[at + 2..at + 2 + name_len]).is_err()
                || (0..12).any(|k| !rd_f32(body, at + 2 + name_len + k * 4).is_finite())
            {
                return false;
            }
            at = end;
        }
        at == body.len()
    }

    /// Is `body` a well-formed `JBND` section: `count` entries of an
    /// existing joint and a finite box with `min <= max`, nothing after.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn check_joint_bounds(body: &[u8], joints: usize) -> bool {
        if body.len() < 4 {
            return false;
        }
        let count = rd_u32(body, 0) as usize;
        if count > joints || body.len() != 4 + count * JBND_ENTRY_BYTES {
            return false;
        }
        (0..count).all(|e| {
            let at = 4 + e * JBND_ENTRY_BYTES;
            let (lo, hi) = (rd_vec3(body, at + 1), rd_vec3(body, at + 13));
            (body[at] as usize) < joints
                && [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z]
                    .iter()
                    .all(|c| c.is_finite())
                && lo.x <= hi.x
                && lo.y <= hi.y
                && lo.z <= hi.z
        })
    }

    /// Markers this model carries (`MRKR`, issue #180).
    pub fn marker_count(&self) -> usize {
        if self.markers.is_empty() {
            0
        } else {
            rd_u32(self.markers, 0) as usize
        }
    }

    /// Every marker, in the order they were baked.
    pub fn markers(&self) -> Markers<'a> {
        Markers {
            rest: self.markers.get(4..).unwrap_or(&[]),
            left: self.marker_count(),
        }
    }

    /// The marker called `name` (`None`: the model has none by that name).
    /// A linear walk over at most [`MAX_MARKERS`] records: look it up once
    /// and keep the result, not every frame, on the consoles.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn marker(&self, name: &str) -> Option<Marker<'a>> {
        self.markers().find(|m| m.name == name)
    }

    /// The box of the vertices joint `j` owns, `(min, max)` in that joint's
    /// space at the bind pose (`JBND`, baked with the manifest's
    /// `joint_bounds = true`). `None`: no box was baked, or the joint owns
    /// no vertex. A box of a rigid joint moves with [`pose_world`]'s matrix
    /// for `j`; a smooth-skinned vertex counts for its heaviest joint.
    ///
    /// [`pose_world`]: Self::pose_world
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn joint_bounds(&self, j: usize) -> Option<(Vec3, Vec3)> {
        let body = self.joint_bounds;
        let count = if body.is_empty() {
            0
        } else {
            rd_u32(body, 0) as usize
        };
        (0..count).find_map(|e| {
            let at = 4 + e * JBND_ENTRY_BYTES;
            (body[at] as usize == j).then(|| (rd_vec3(body, at + 1), rd_vec3(body, at + 13)))
        })
    }

    /// Joint `j`'s matrix in world space: `model` (the draw's model matrix)
    /// times the joint's model-space [`pose_world`](Self::pose_world) matrix
    /// for `anim` (the rest pose when `None`). `None` when the model has no
    /// joint `j`. This mesh must carry the pose table the `anim` names, if
    /// any ([`with_poses`](Self::with_poses)); a plain clip needs none.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn joint_world(&self, j: usize, anim: Option<AnimRef>, model: &Mat34) -> Option<Mat34> {
        let mut w = [Mat34::IDENTITY; POSE_JOINTS];
        let n = self.pose_world(anim, &mut w);
        (j < n).then(|| model.mul(&w[j]))
    }

    /// Marker `name`'s matrix in world space: `model` times the marker's
    /// joint's posed matrix for `anim` times the marker's local matrix (a
    /// marker under no joint is just `model` times its own). `None` when
    /// the model has no such marker.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn marker_world(&self, name: &str, anim: Option<AnimRef>, model: &Mat34) -> Option<Mat34> {
        let m = self.marker(name)?;
        match m.joint {
            None => Some(model.mul(&m.local)),
            Some(j) => self
                .joint_world(j, anim, model)
                .map(|world| world.mul(&m.local)),
        }
    }

    /// A layer's samples of one role at joint `j`, blended by weight
    /// (rotations summed on the first one's hemisphere, normalized);
    /// `None` when the layer has none located. Out of line, small: the
    /// layered path's inner loop.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    #[allow(clippy::too_many_arguments)]
    fn blend_role(
        skel: &Skeleton,
        samples: &[crate::anim::PoseSample],
        at: &pose_cache::Samples,
        offs: &[[u16; POSE_JOINTS]; crate::anim::MAX_POSE_SAMPLES],
        cached: Option<&[Option<&PoseCacheEntry>; crate::anim::MAX_POSE_SAMPLES]>,
        j: usize,
        l: usize,
        role: crate::anim::SampleRole,
    ) -> Option<(Vec3, Quat, Vec3)> {
        let mut w_sum = 0.0f32;
        let (mut t, mut s) = (Vec3::ZERO, Vec3::ZERO);
        let mut q = Quat::new(0.0, 0.0, 0.0, 0.0);
        let mut first: Option<Quat> = None;
        for (i, x) in samples.iter().enumerate() {
            if x.layer as usize != l || x.role != role {
                continue;
            }
            if !at.has(i) {
                continue;
            }
            let c = at.at[i];
            let (st, sq, ss) = match cached.and_then(|k| k[i]).and_then(|e| e.get(j)) {
                Some(v) => v,
                None => Self::sample_any(skel, c, j, &offs[i]),
            };
            let w = x.weight;
            let sq = match first {
                Some(f) if f.dot(sq) < 0.0 => Quat::new(-sq.x, -sq.y, -sq.z, -sq.w),
                Some(_) => sq,
                None => {
                    first = Some(sq);
                    sq
                }
            };
            t += st * w;
            s += ss * w;
            q = Quat::new(
                q.x + sq.x * w,
                q.y + sq.y * w,
                q.z + sq.z * w,
                q.w + sq.w * w,
            );
            w_sum += w;
        }
        (w_sum > 0.0).then(|| {
            let k = 1.0 / w_sum;
            (t * k, q.normalized(), s * k)
        })
    }

    /// The model's foot IK chains (`IKCH`).
    pub fn ik_chains(&self) -> Option<crate::anim::ik::Chains> {
        self.skeleton.map(|s| s.ik).filter(|c| c.legs > 0)
    }

    /// Number of helper joint rules (`HLPR`, issue #396); 0 without helpers
    /// or on the N64.
    pub fn helper_count(&self) -> usize {
        #[cfg(not(target_os = "none"))]
        {
            self.skeleton
                .map_or(0, |s| crate::anim::helpers::count(s.helpers))
        }
        #[cfg(target_os = "none")]
        {
            0
        }
    }

    /// This mesh with its helper joint rules disabled (for side-by-side
    /// comparison in tools and tests).
    #[cfg_attr(target_os = "none", allow(unused_mut))]
    pub fn without_helpers(mut self) -> Mesh<'a> {
        #[cfg(not(target_os = "none"))]
        if let Some(s) = &mut self.skeleton {
            s.helpers = &[];
        }
        self
    }

    /// Apply the model's baked helper joint rules (`HLPR`, issue #396) to a
    /// model-space joint pose buffer `world` (such as one constructed for
    /// range-of-motion poses by `model bend`). No-op without `HLPR`.
    #[cfg(not(target_os = "none"))]
    pub fn apply_helpers(&self, world: &mut [Mat34]) {
        if let Some(skel) = self.skeleton
            && !skel.helpers.is_empty()
            && world.len() >= skel.joint_count
        {
            crate::anim::helpers::solve(world, skel.joints, skel.joint_count, skel.helpers);
        }
    }

    /// The model's spring chains (`SPRG`, issue #399), `None` without any and
    /// on the N64. Read by [`from_tmdl`](Self::from_tmdl), and from a layout by
    /// [`with_markers`](Self::with_markers).
    pub fn spring_rig(&self) -> Option<crate::anim::SpringRig<'a>> {
        #[cfg(not(target_os = "none"))]
        {
            crate::anim::SpringRig::parse(self.springs, self.skeleton?.joint_count)
        }
        #[cfg(target_os = "none")]
        {
            None
        }
    }

    /// Clip byte offset + the two frames around `time` and the blend factor
    /// between them (`None` if the clip is not in this mesh).
    fn locate(skel: &Skeleton, clip: ClipId, time: f32) -> Option<ClipSample> {
        let mut at = 0;
        for _ in 0..skel.clip_count {
            let frames = rd_u32(skel.clips, at + 8) as usize;
            if rd_u32(skel.clips, at) == clip.0 {
                let fps = rd_f32(skel.clips, at + 4);
                let looping = rd_u32(skel.clips, at + 12) & 1 != 0;
                let last = (frames - 1) as f32;
                let mut f = if fps > 0.0 { time * fps } else { 0.0 };
                if looping && last > 0.0 {
                    f %= last;
                    if f < 0.0 {
                        f += last;
                    }
                } else {
                    f = f.clamp(0.0, last);
                }
                let f0 = f as usize;
                let f1 = (f0 + 1).min(frames - 1);
                return Some(ClipSample {
                    at,
                    f0,
                    f1,
                    k: f - f0 as f32,
                });
            }
            at += Self::clip_size(skel, at);
        }
        None
    }

    /// Each joint's track offset in a compressed clip (once per pose).
    fn offsets_of(skel: &Skeleton, s: Option<ClipSample>, out: &mut [u16; POSE_JOINTS]) {
        if let Some(s) = s
            && skel.compressed
        {
            let (.., at, n) = crate::anim::anmc::clip_header(skel.clips, s.at);
            crate::anim::anmc::joint_offsets(&skel.clips[at..at + n], skel.joint_count, out);
        }
    }

    /// Local `(t, q, s)` of joint `j` at a located clip time; `offs` from
    /// [`Self::offsets_of`] for compressed clips.
    #[inline]
    fn sample_any(
        skel: &Skeleton,
        s: ClipSample,
        j: usize,
        offs: &[u16; POSE_JOINTS],
    ) -> (Vec3, Quat, Vec3) {
        if skel.compressed {
            let (.., at, n) = crate::anim::anmc::clip_header(skel.clips, s.at);
            crate::anim::anmc::sample_joint(
                &skel.clips[at..at + n],
                offs[j] as usize,
                s.f0 as f32 + s.k,
            )
        } else {
            Self::sample_joint(skel, s, j)
        }
    }

    /// Local `(t, q, s)` of joint `j` at a located clip time.
    fn sample_joint(skel: &Skeleton, s: ClipSample, j: usize) -> (Vec3, Quat, Vec3) {
        let base = s.at + CLIP_HEADER;
        let a = rd_trs(
            skel.clips,
            base + (s.f0 * skel.joint_count + j) * SAMPLE_BYTES,
        );
        let b = rd_trs(
            skel.clips,
            base + (s.f1 * skel.joint_count + j) * SAMPLE_BYTES,
        );
        lerp_trs(a, b, s.k)
    }

    /// Smooth skinning data present (`SKW2`, or `SKW4`)?
    pub fn has_blend(&self) -> bool {
        self.blend.is_some() || self.has_wide_skin()
    }

    /// Four-weight skinning data present (`SKW4`, the PC and Web tier)?
    /// Always `false` in a console build, which refuses the section.
    #[inline]
    pub fn has_wide_skin(&self) -> bool {
        !cfg!(any(target_os = "none", target_os = "horizon")) && self.wide.is_some()
    }

    /// Second joint and its weight (0..1) for vertex `i`, if blended by
    /// `SKW2`. A four-weight mesh answers `None` here: read it with
    /// [`influences`](Self::influences).
    #[inline]
    pub fn blend_of(&self, i: usize) -> Option<(usize, f32)> {
        let b = self.blend?;
        let w = b[i * 2 + 1];
        (w != 0).then(|| (b[i * 2] as usize, w as f32 * (1.0 / 255.0)))
    }

    /// Vertex `i`'s `SKW2` record as baked: (second joint, weight byte).
    /// `None` without `SKW2` (and on a four-weight mesh).
    #[inline]
    pub fn blend_raw(&self, i: usize) -> Option<[u8; 2]> {
        let b = self.blend?;
        Some([b[i * 2], b[i * 2 + 1]])
    }

    /// Vertex `i`'s `SKW4` record as baked: three joints, then their three
    /// weight bytes. `None` without `SKW4`. What the GPU path uploads, so
    /// its weights are the CPU path's own bytes.
    #[inline]
    pub fn wide_raw(&self, i: usize) -> Option<[u8; 6]> {
        if !self.has_wide_skin() {
            return None;
        }
        let w = self.wide?;
        let r = &w[i * 6..i * 6 + 6];
        Some([r[0], r[1], r[2], r[3], r[4], r[5]])
    }

    /// The joints that move vertex `i` and their weights, whatever the
    /// skinning: rigid `[(joint, 1), ..]`, `SKW2` two, `SKW4` up to four.
    /// Unused slots are `(0, 0.0)`; the weights sum to 1 (to within the
    /// byte steps of 1/255). A static mesh answers joint 0, weight 1. The
    /// GPU path packs the same bytes, so both read the same weights.
    #[inline]
    pub fn influences(&self, i: usize) -> [(usize, f32); MAX_SKIN_WEIGHTS] {
        const K: f32 = 1.0 / 255.0;
        let j0 = self.joint_of(i);
        if self.has_wide_skin()
            && let Some(w) = self.wide
        {
            let r = &w[i * 6..i * 6 + 6];
            let w0 = 255 - (r[3] as u32 + r[4] as u32 + r[5] as u32);
            return [
                (j0, w0 as f32 * K),
                (r[0] as usize, r[3] as f32 * K),
                (r[1] as usize, r[4] as f32 * K),
                (r[2] as usize, r[5] as f32 * K),
            ];
        }
        match self.blend_of(i) {
            Some((j2, w)) => [(j0, 1.0 - w), (j2, w), (0, 0.0), (0, 0.0)],
            None => [(j0, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)],
        }
    }

    /// Joint driving vertex `i` (0 for static meshes).
    #[inline]
    fn joint_of(&self, i: usize) -> usize {
        self.skeleton.map_or(0, |s| s.joint_of_vertex[i] as usize)
    }

    /// Joint driving vertex `i` (0 for static meshes) — the heaviest one
    /// when the mesh blends two (`blend_of` gives the second).
    pub fn joint_of_vertex(&self, i: usize) -> usize {
        self.joint_of(i)
    }

    /// Vertex `i` in model space under the skinning matrices `joints`
    /// (from [`pose`](Self::pose), `count` of them): what the T&L
    /// transforms, for tools that measure a pose (foot contact, bounds,
    /// a pose baked into a static mesh). Static meshes return the bind
    /// position.
    pub fn posed_position(&self, i: usize, joints: &[Mat34], count: usize) -> Vec3 {
        let p = self.position(i);
        if count == 0 || self.skeleton.is_none() {
            return p;
        }
        if self.has_wide_skin() {
            return skin_wide_point(joints, count, &self.influences(i), p);
        }
        let a = joints[self.joint_of(i).min(count - 1)].transform_point(p);
        match self.blend_of(i) {
            // The T&L's own expression, so tools measure what it draws.
            Some((j, w)) if j < count => a + (joints[j].transform_point(p) - a) * w,
            _ => a,
        }
    }

    /// Normal `i` under `joints` (rotated like the T&L does; not
    /// renormalized).
    pub fn posed_normal(&self, i: usize, joints: &[Mat34], count: usize) -> Vec3 {
        let n = self.normal(i);
        if count == 0 || self.skeleton.is_none() {
            return n;
        }
        if self.has_wide_skin() {
            return skin_wide_dir(joints, count, &self.influences(i), n);
        }
        let a = joints[self.joint_of(i).min(count - 1)].transform_dir(n);
        match self.blend_of(i) {
            Some((j, w)) if j < count => a + (joints[j].transform_dir(n) - a) * w,
            _ => a,
        }
    }

    #[cfg(test)]
    fn joint_of_first(&self, j: usize) -> Option<usize> {
        (0..self.vertex_count).find(|&i| self.joint_of(i) == j)
    }
}

/// A sphere around a skinned mesh in the pose `joints` (one model-space
/// matrix per joint), from its [`Mesh::joint_reach`]: a skinned vertex lies
/// between where its joints would put it, so around the joints' moved boxes
/// it is never outside. `None` when no joint moves a vertex.
#[cfg(not(target_os = "none"))]
pub fn posed_sphere(reach: &[Option<(Vec3, Vec3)>], joints: &[Mat34]) -> Option<(Vec3, f32)> {
    let mut all: Option<(Vec3, Vec3)> = None;
    for (m, b) in joints.iter().zip(reach) {
        let Some((lo, hi)) = *b else { continue };
        let (c, h) = (m.transform_point((lo + hi) * 0.5), (hi - lo) * 0.5);
        let half = |r: usize| {
            let [x, y, z, _] = m.m[r];
            x.abs() * h.x + y.abs() * h.y + z.abs() * h.z
        };
        let h = Vec3::new(half(0), half(1), half(2));
        let (lo, hi) = all.unwrap_or((c - h, c + h));
        let (a, b) = (c - h, c + h);
        all = Some((
            Vec3::new(lo.x.min(a.x), lo.y.min(a.y), lo.z.min(a.z)),
            Vec3::new(hi.x.max(b.x), hi.y.max(b.y), hi.z.max(b.z)),
        ));
    }
    all.map(|(lo, hi)| box_sphere(lo, hi))
}

/// The sphere around a box, a hair over (the T&L culls one that only
/// touches the view).
#[cfg(not(target_os = "none"))]
pub fn box_sphere(lo: Vec3, hi: Vec3) -> (Vec3, f32) {
    let h = (hi - lo) * 0.5;
    (
        (lo + hi) * 0.5,
        crate::math3d::sqrt(h.dot(h)) * 1.001 + 1e-4,
    )
}

/// A point under four weighted joints: the sum of each joint's matrix on
/// the point, by weight (`SKW4`). The oracle the GPU's vertex stage matches
/// (`shaders_tnl.wgsl`'s `skin_wide`). A weight of 0 is skipped; a joint
/// past `count` stands in as the last one, like [`Mesh::posed_position`].
#[inline]
pub(crate) fn skin_wide_point(
    mats: &[Mat34],
    count: usize,
    inf: &[(usize, f32); MAX_SKIN_WEIGHTS],
    p: Vec3,
) -> Vec3 {
    let mut out = Vec3::ZERO;
    for &(j, w) in inf {
        if w != 0.0 {
            out += mats[j.min(count - 1)].transform_point(p) * w;
        }
    }
    out
}

/// [`skin_wide_point`] for a direction (a normal; not renormalized).
#[inline]
pub(crate) fn skin_wide_dir(
    mats: &[Mat34],
    count: usize,
    inf: &[(usize, f32); MAX_SKIN_WEIGHTS],
    d: Vec3,
) -> Vec3 {
    let mut out = Vec3::ZERO;
    for &(j, w) in inf {
        if w != 0.0 {
            out += mats[j.min(count - 1)].transform_dir(d) * w;
        }
    }
    out
}

/// Perspective camera. World space is Y-up, **left-handed** (+X right,
/// +Y up, +Z forward — the same frame as Unity); the projection flips Y
/// into the engine's Y-down screen space.
///
/// Build one with `..Camera3::DEFAULT` so a field added later keeps working:
/// `Camera3 { eye, target, fov_y, ..Camera3::DEFAULT }`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Camera3 {
    pub eye: Vec3,
    pub target: Vec3,
    /// Vertical field of view, radians.
    pub fov_y: f32,
    /// Which way is up on the screen (world space; need not be unit length,
    /// but must not be parallel to the view direction). `+Y` by default; a
    /// tilted one banks the picture (roll). [`Camera3::rolled`] makes it
    /// from an angle. A zero vector means `+Y`.
    pub up: Vec3,
    /// Distance of the near plane along the view axis, world units. Nothing
    /// nearer is drawn, and it sets the z-buffer's shape (`1 - near / z`):
    /// a farther plane buys depth precision. It is clamped to
    /// [`Camera3::NEAR_MIN`]`..=`[`Camera3::NEAR_MAX`] (a NaN or a
    /// non-positive value is [`NEAR_PLANE`]); read the value in use with
    /// [`Camera3::near_plane`]. The N64's RSP overlay bakes [`NEAR_PLANE`]:
    /// any other value takes the CPU T&L there ([`RspReject::CustomNear`]).
    pub near: f32,
}

impl Camera3 {
    /// What the default camera is, as a constant (struct update syntax in
    /// consts and statics: `..Camera3::DEFAULT`): at z = -5 looking at the
    /// origin, +Y up, 60 degrees, the near plane at [`NEAR_PLANE`].
    pub const DEFAULT: Camera3 = Camera3 {
        eye: Vec3::new(0.0, 0.0, -5.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        up: Vec3::new(0.0, 1.0, 0.0),
        near: NEAR,
    };

    /// The nearest `near` a camera keeps. Below it the N64's 18-bit z-buffer
    /// (`1 - near / z`, saturating where `z > near * 2^18`) can no longer
    /// tell [`RSP_MAX_DEPTH`] apart from infinity: `6000 / 2^18 = 0.023`.
    pub const NEAR_MIN: f32 = 0.025;
    /// The farthest `near` a camera keeps: past a meter the near plane
    /// slices whole characters, and the N64's RSP overlay holds
    /// `near * 0x7FFF` in a signed 16-bit lane.
    pub const NEAR_MAX: f32 = 1.0;

    /// The view matrix: world to camera space, looking from `eye` toward
    /// `target` with `up` on top of the picture.
    pub fn view(&self) -> Mat34 {
        let up = if self.up.dot(self.up) > 1e-12 {
            self.up
        } else {
            Vec3::new(0.0, 1.0, 0.0)
        };
        Mat34::look_at(self.eye, self.target, up)
    }

    /// The near plane in use: [`near`](Self::near) clamped to
    /// [`NEAR_MIN`](Self::NEAR_MIN)`..=`[`NEAR_MAX`](Self::NEAR_MAX), or
    /// [`NEAR_PLANE`] when it is NaN or not positive.
    pub fn near_plane(&self) -> f32 {
        // A comparison with NaN is false: it takes the `else`, like <= 0.
        if self.near > 0.0 {
            self.near.clamp(Self::NEAR_MIN, Self::NEAR_MAX)
        } else {
            NEAR
        }
    }

    /// This camera banked by `radians` about its view axis, on top of the
    /// roll its `up` already has. Positive turns the camera clockwise as its
    /// operator sees it (the `up` leans toward the right), so the world
    /// turns counter-clockwise on the screen and the horizon rises toward
    /// the right. A camera looking along its `up` is returned as it is.
    pub fn rolled(mut self, radians: f32) -> Camera3 {
        let f = (self.target - self.eye).normalized();
        let right = self.view().m[0];
        let right = Vec3::new(right[0], right[1], right[2]);
        if f == Vec3::ZERO || right == Vec3::ZERO {
            return self;
        }
        let up = f.cross(right);
        self.up = up * crate::math3d::cos(radians) + right * crate::math3d::sin(radians);
        self
    }

    /// Where world point `p` lands on a `screen`-pixel picture (origin
    /// top-left, Y down): the very projection [`tessellate`] gives a vertex
    /// there, bit for bit, on every target. `None` for a point behind the
    /// near plane (nothing there is drawn, and its projection mirrors). A
    /// point in front of the camera but outside the picture is `Some`, with
    /// coordinates outside `0..screen`; [`world_to_screen_visible`]
    /// (Self::world_to_screen_visible) answers `None` for it too. A
    /// stereo eye or a camera that moves every frame needs
    /// [`TnlContext::world_to_screen`], which reuses its constants.
    pub fn world_to_screen(&self, p: Vec3, screen: Vec2) -> Option<Vec2> {
        project_point(
            &self.view(),
            focal_length(self.fov_y, screen.y),
            screen * 0.5,
            self.near_plane(),
            p,
        )
    }

    /// [`world_to_screen`](Self::world_to_screen), `None` also when the
    /// point falls outside the `screen` rectangle (`0 <= x < w`,
    /// `0 <= y < h`): a marker to show only when it is on the picture.
    pub fn world_to_screen_visible(&self, p: Vec3, screen: Vec2) -> Option<Vec2> {
        self.world_to_screen(p, screen)
            .filter(|s| s.x >= 0.0 && s.y >= 0.0 && s.x < screen.x && s.y < screen.y)
    }
}

impl Default for Camera3 {
    fn default() -> Self {
        Camera3::DEFAULT
    }
}

/// Focal length in pixels for a vertical field of view on a picture
/// `screen_h` pixels tall: the one expression [`TnlContext::new`] and
/// [`Camera3::world_to_screen`] share.
pub(crate) fn focal_length(fov_y: f32, screen_h: f32) -> f32 {
    let half_fov = fov_y * 0.5;
    crate::math3d::cos(half_fov) / crate::math3d::sin(half_fov) * screen_h * 0.5
}

/// A world point through `view` to the picture: `tessellate`'s projection
/// (`center + v * (focal * (1 / z))`, Y flipped), `None` at or behind `near`.
#[inline]
fn project_point(view: &Mat34, focal: f32, center: Vec2, near: f32, p: Vec3) -> Option<Vec2> {
    let v = view.transform_point(p);
    if v.z <= near {
        return None;
    }
    let k = focal * (1.0 / v.z);
    Some(Vec2::new(center.x + v.x * k, center.y - v.y * k))
}

/// Distance fog blended into vertex colors (the N64 classic: hides the far
/// clip and sells depth). Disabled when `far <= near`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fog {
    pub color: Color,
    /// View depth where fog starts / reaches full strength.
    pub near: f32,
    pub far: f32,
}

impl Fog {
    pub const NONE: Fog = Fog {
        color: Color::BLACK,
        near: 0.0,
        far: 0.0,
    };

    pub fn enabled(&self) -> bool {
        self.far > self.near
    }
}

/// Directional light + ambient floor (one color, or sky and ground) + rim
/// + fog — the whole lighting model.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Light {
    /// Direction the light travels (world space); normalized by the caller
    /// or in [`tessellate`].
    pub dir: Vec3,
    /// 0..1 base intensity every face receives.
    pub ambient: f32,
    /// Color of the directional light.
    pub color: Color,
    /// Color of the ambient floor: everywhere, or the sky's half with a
    /// [`Light::ground`].
    pub ambient_color: Color,
    pub fog: Fog,
    /// A two-color ambient (Bongo-Kart #181): a vertex whose world normal
    /// points straight down takes this color as its ambient, one pointing
    /// up `ambient_color`, and the ones between a mix by the normal's
    /// height (`t = n.y / 2 + 1/2`). A kart stays readable from below at
    /// dusk and the ground's bounce tints it, per vertex, at no cost on the
    /// PC's GPU T&L. `None`: `ambient_color` everywhere, as before. A lit
    /// draw under a light with it leaves the N64's RSP and the 3DS's
    /// PICA200 for the CPU T&L ([`RspReject::LightTerms`]).
    pub ground: Option<Color>,
    /// Light toward the silhouettes ([`Rim`]); [`Rim::NONE`] by default.
    pub rim: Rim,
}

/// A rim light (Bongo-Kart #181): `color × strength × (1 − n·v)²` added to
/// each lit vertex's light, `n` its normal and `v` the direction from it to
/// the camera. Nothing where a surface faces the camera, the most where it
/// turns away: outlines a character against a dark scene. It lights like
/// the sun (it multiplies the surface's color) and is evaluated per vertex,
/// so low-poly meshes show it in steps. Set it for the draws that need it
/// (`set_light` before them, the plain light after): a floor seen at a
/// grazing angle catches it too.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rim {
    pub color: Color,
    /// 0 = off; 1 = the color at full strength on the silhouette.
    pub strength: f32,
}

impl Rim {
    /// No rim light.
    pub const NONE: Rim = Rim {
        color: Color::WHITE,
        strength: 0.0,
    };
}

impl Light {
    /// [`DEFAULT_LIGHT`].
    pub const DEFAULT: Light = DEFAULT_LIGHT;

    /// A two-color ambient or a rim light is on: lit draws take the lit
    /// copy of the T&L (`render3d/lit.rs`) on every target but the PC's
    /// GPU T&L, which evaluates both itself.
    pub fn has_terms(&self) -> bool {
        self.ground.is_some() || self.rim.strength > 0.0
    }
}

/// The engine's default key light: from above-left-behind the camera.
pub const DEFAULT_LIGHT: Light = Light {
    dir: Vec3::new(0.4, -0.8, 0.45),
    ambient: 0.35,
    color: Color::WHITE,
    ambient_color: Color::WHITE,
    fog: Fog::NONE,
    ground: None,
    rim: Rim::NONE,
};

/// A [`LocalLight`] in view space with its per-frame constants (the
/// per-vertex tier, [`TnlContext::with_local_lights`]).
#[derive(Clone, Copy, PartialEq, Debug)]
struct ViewLight {
    pos: Vec3,
    /// `color × intensity` as 0..1 factors.
    color: [f32; 3],
    radius: f32,
    inv_r2: f32,
    /// Spot: the axis (view space, unit), `cos` of the outer half-angle and
    /// `1 / (cos inner - cos outer)`; `None` for a point light.
    spot: Option<(Vec3, f32, f32)>,
}

const NO_LIGHT: ViewLight = ViewLight {
    pos: Vec3::ZERO,
    color: [0.0; 3],
    radius: 0.0,
    inv_r2: 0.0,
    spot: None,
};

/// One screen-space triangle ready for a backend rasterizer.
#[derive(Clone, Copy, Debug)]
pub struct ScreenTri {
    pub pts: [Vec2; 3],
    pub colors: [Color; 3],
    /// Painter sort key: view-space depth of the triangle's **farthest**
    /// vertex (larger = farther). Farthest-vertex keys make a surface that
    /// extends behind an object draw before the object standing on it —
    /// centroid keys painted floors over players and walls over doors.
    pub depth: f32,
    /// Per-vertex normalized depth for z-buffered rasterizers:
    /// `1 - NEAR/z` — 0.0 at the near plane rising toward 1.0 at infinity
    /// (hyperbolic: more precision close up, where it matters). PC writes it
    /// to the wgpu depth buffer, the N64 to the RDP z-buffer; the 3DS uses
    /// the per-triangle average (citro2d has one depth per draw). Painter
    /// order (the batch sort) stays as the tie-break for equal depths.
    pub z: [f32; 3],
    /// Texture coordinates (zero for untextured draws).
    pub uv: [Vec2; 3],
    /// View-space depth per vertex (> 0): perspective-correct texturing
    /// (RDP W on N64, clip-space w on PC/3DS).
    pub w: [f32; 3],
}

/// Sort key of a batch triangle in painter order: farthest first
/// ([`ScreenTri::depth`] descending), ties in submission order (`index`).
/// Backends sort these 8-byte keys (plus a texture group in the high word
/// of a pair) instead of the 88-byte triangles: on the N64 moving the
/// triangles themselves cost more than the whole rest of the sort, and the
/// explicit tie-break makes the order identical on every target, whatever
/// the sort algorithm.
#[inline]
pub fn painter_key(depth: f32, index: usize) -> u64 {
    // View depths are > NEAR > 0, where IEEE-754 bit patterns order like
    // the values; inverting them makes "farther" sort first.
    (((!depth.to_bits()) as u64) << 32) | index as u64
}

/// Index back out of a [`painter_key`].
#[inline]
pub fn painter_index(key: u64) -> usize {
    (key & 0xFFFF_FFFF) as usize
}

const NEAR: f32 = 0.05;
/// The near plane's view depth (hardware T&L paths project like [`tessellate`]).
pub const NEAR_PLANE: f32 = NEAR;
/// Guard band: side planes sit at 1.5x the screen so clipped coordinates stay
/// bounded (RDP fixed-point safety) without visible clipping at the borders.
const GUARD: f32 = 1.5;
/// A triangle clipped by up to 5 planes gains at most one vertex per plane.
const MAX_POLY: usize = 8;
/// Edges spanning more than this much view depth are bisected before
/// projection, for the draws [`split_policy`] picks: painter sorting (the
/// blending order) is only as good as how depth-uniform each triangle is,
/// and per-vertex fog and perspective-free texture paths need the extra
/// vertices. The rule looks at one edge at a time, so neighbors split
/// shared edges identically (no cracks).
pub const DEPTH_SPLIT: f32 = 3.0;

/// The light direction in model space, for a draw whose world normals are
/// a rotation of its unit model normals. With orthogonal columns,
/// `M = R·S` (rotation, per-axis scale `S`, no shear), and `normalize(M·n)`
/// is `R·n` when the scale is uniform, or when every normal lies on an axis
/// (castle64's stretched blocks): then `(R·n)·l = n·(Rᵀ·l)`, and `Rᵀ·l` is
/// each column's unit vector dotted with `l`. One transform per draw instead
/// of a normal transform, a square root and a division per vertex. `None`
/// for shear, for non-uniform scale with free normals, or when the normals
/// aren't unit length.
fn model_space_light(mesh: &Mesh, model: &Mat34, ldir: Vec3) -> Option<Vec3> {
    if !mesh.unit_normals {
        return None;
    }
    let m = &model.m;
    let col = |c: usize| Vec3::new(m[0][c], m[1][c], m[2][c]);
    let (a, b, c) = (col(0), col(1), col(2));
    let (la, lb, lc) = (a.dot(a), b.dot(b), c.dot(c));
    let big = la.max(lb).max(lc);
    // The core's sin/cos are approximations (~1e-4), so its rotation
    // matrices are orthonormal only to ~1e-4; 3e-3 still keeps the lighting
    // error under a quarter of a color step.
    let tol = big * 3e-3;
    let near = |x: f32, y: f32| (x - y).abs() <= tol;
    let orthogonal = la.min(lb).min(lc) > 0.0
        && a.dot(b).abs() <= tol
        && a.dot(c).abs() <= tol
        && b.dot(c).abs() <= tol;
    let uniform = near(la, lb) && near(la, lc);
    if !orthogonal || !(uniform || mesh.axis_normals) {
        return None;
    }
    let unit = |v: Vec3, len2: f32| v.dot(ldir) / crate::math3d::sqrt(len2);
    Some(Vec3::new(unit(a, la), unit(b, lb), unit(c, lc)))
}

/// [`model_space_light`] for a flat-shaded draw on the RSP. With orthogonal
/// columns, `M = R·S` (rotation, positive per-axis scale), and the CPU
/// path's world-space face normal is `R · normalize(S⁻¹ · n)` for the
/// model-space face normal `n`: the N64 bakes `normalize(S⁻¹ · n)` into a
/// flat copy per scale ratio ([`flat_normal`]) and lights it with `Rᵀ · l`,
/// returned here. `None` for shear or a mirror (`det M < 0` flips a cross
/// product).
#[cold]
#[inline(never)]
fn flat_space_light(model: &Mat34, ldir: Vec3) -> Option<Vec3> {
    let m = &model.m;
    let col = |c: usize| Vec3::new(m[0][c], m[1][c], m[2][c]);
    let (a, b, c) = (col(0), col(1), col(2));
    let (la, lb, lc) = (a.dot(a), b.dot(b), c.dot(c));
    let tol = la.max(lb).max(lc) * 3e-3;
    let orthogonal = la.min(lb).min(lc) > 0.0
        && a.dot(b).abs() <= tol
        && a.dot(c).abs() <= tol
        && b.dot(c).abs() <= tol
        && a.cross(b).dot(c) > 0.0;
    if !orthogonal {
        return None;
    }
    let unit = |v: Vec3, len2: f32| v.dot(ldir) / crate::math3d::sqrt(len2);
    Some(Vec3::new(unit(a, la), unit(b, lb), unit(c, lc)))
}

/// Triangles per segment of a mesh's flat RSP copy: each face gets three
/// vertices of its own (its face normal), [`RSP_SEG_VERTS`] / 3.
pub const RSP_FLAT_SEG_TRIS: usize = RSP_SEG_VERTS / 3;

/// Segments of a mesh's flat RSP copy (the N64 renderer bakes it the first
/// time the mesh is drawn `Shading::Flat` on the RSP).
pub fn rsp_flat_segments(mesh: &Mesh) -> usize {
    (mesh.index_count / 3).div_ceil(RSP_FLAT_SEG_TRIS)
}

/// The model-space unit normal of triangle `t` (its three indices): what
/// the CPU path's flat shading derives in world space, before the model
/// matrix. Zero for a degenerate triangle.
pub fn face_normal(mesh: &Mesh, t: [usize; 3]) -> Vec3 {
    let p = t.map(|i| mesh.position(i));
    let n = (p[1] - p[0]).cross(p[2] - p[0]);
    let l2 = n.dot(n);
    if l2 > 0.0 {
        n * (1.0 / crate::math3d::sqrt(l2))
    } else {
        Vec3::ZERO
    }
}

/// The scale ratios a flat RSP copy is baked for: each axis scale of
/// `model` over the largest, rounded to 1/256 (`M = R·S`,
/// [`flat_space_light`]). Draws with the same ratios share a copy; the
/// rounding moves a face normal by under a color step, and keeps an
/// animated rotation (scales 1 ± 1e-4 from the core's sin/cos) on one copy.
pub fn flat_ratios(model: &Mat34) -> [u16; 3] {
    let s = model.axis_scales_sq();
    let s = [s.x, s.y, s.z].map(crate::math3d::sqrt);
    let big = s[0].max(s[1]).max(s[2]);
    s.map(|v| crate::math3d::to_i32(v / big * 256.0 + 0.5).clamp(1, 256) as u16)
}

/// A flat copy's vertex normal for face normal `n` under scale `ratios`
/// ([`flat_ratios`]): `normalize(S⁻¹ · n)`.
pub fn flat_normal(n: Vec3, ratios: [u16; 3]) -> Vec3 {
    let v = Vec3::new(
        n.x / ratios[0] as f32,
        n.y / ratios[1] as f32,
        n.z / ratios[2] as f32,
    );
    let l2 = v.dot(v);
    if l2 > 0.0 {
        v * (1.0 / crate::math3d::sqrt(l2))
    } else {
        Vec3::ZERO
    }
}

/// Vertices per RSP mesh segment: the N64 overlay transforms a segment into
/// DMEM, then draws its triangles (local u8 indices).
pub const RSP_SEG_VERTS: usize = 32;
/// Triangles per RSP mesh segment (the overlay's index space).
pub const RSP_SEG_TRIS: usize = 64;
/// Segments per RSP mesh. The overlay fetches one table entry per segment,
/// so this only bounds a copy's RAM (64 segments of 32 vertices).
pub const RSP_MAX_SEGS: usize = 64;
/// How far beyond the screen an RSP draw may reach, as a multiple of the
/// half screen (the CPU path's guard band is 1.5). The overlay does not
/// clip: it only needs every vertex past NEAR and inside its fixed-point
/// ranges — screen coordinates are s13.2 (±8192 px: 4× a 320-wide screen
/// is ±640) and the RDP scissors the rest. A wider band keeps props at the
/// screen edges on the fast path instead of CPU-clipping them for pixels
/// nobody sees (~3–4 ms per prop on the N64).
pub const RSP_BAND: f32 = 4.0;
/// Farthest view depth (including the bounding radius) an RSP draw may
/// reach: the overlay's s15.16 clip coordinates go to ~RSP_BAND × the
/// depth (|x| < 32768).
pub const RSP_MAX_DEPTH: f32 = 6_000.0;
/// Largest model axis scale an RSP draw may use (its matrix entries are
/// s15.16 too).
pub const RSP_MAX_SCALE: f32 = 4_000.0;

/// What [`rsp_split`] hands each segment to: its vertices (global indices,
/// local order) and triangles (local indices).
pub type RspSegmentFn<'a> = dyn FnMut(&[u16], &[[u8; 3]]) + 'a;

/// Split a mesh's triangles, in source order, into the N64 overlay's
/// segments: at most [`RSP_SEG_VERTS`] distinct vertices and
/// [`RSP_SEG_TRIS`] triangles each. `emit` gets each segment's vertices
/// (global indices, in local order) and its triangles (local indices).
/// Returns the segment count. No allocation: the PC (work baseline) and the
/// N64 (the RSP copy) run the same split.
pub fn rsp_split(mesh: &Mesh, emit: &mut RspSegmentFn) -> usize {
    rsp_split_where(mesh, &|_| true, emit)
}

/// [`rsp_split`] of the triangles `keep` accepts (a rigid mesh's part:
/// [`rsp_part_split`]).
fn rsp_split_where(mesh: &Mesh, keep: &dyn Fn([u16; 3]) -> bool, emit: &mut RspSegmentFn) -> usize {
    let mut verts = [0u16; RSP_SEG_VERTS];
    let mut tris = [[0u8; 3]; RSP_SEG_TRIS];
    let (mut nv, mut nt, mut segs) = (0usize, 0usize, 0usize);
    for t in mesh.indices.as_flattened().as_chunks::<6>().0 {
        let idx = [
            u16::from_le_bytes([t[0], t[1]]),
            u16::from_le_bytes([t[2], t[3]]),
            u16::from_le_bytes([t[4], t[5]]),
        ];
        if !keep(idx) {
            continue;
        }
        let new = (0..3)
            .filter(|&k| !verts[..nv].contains(&idx[k]) && !idx[..k].contains(&idx[k]))
            .count();
        if nv + new > RSP_SEG_VERTS || nt == RSP_SEG_TRIS {
            emit(&verts[..nv], &tris[..nt]);
            segs += 1;
            (nv, nt) = (0, 0);
        }
        for k in 0..3 {
            let l = match verts[..nv].iter().position(|&v| v == idx[k]) {
                Some(l) => l,
                None => {
                    verts[nv] = idx[k];
                    nv += 1;
                    nv - 1
                }
            };
            tris[nt][k] = l as u8;
        }
        nt += 1;
    }
    if nt > 0 {
        emit(&verts[..nv], &tris[..nt]);
        segs += 1;
    }
    segs
}

/// Can the N64's RSP T&L path hold this mesh at all? Static (no skeleton,
/// no smooth skinning), untextured, opaque vertex colors, unit normals,
/// coordinates inside the overlay's s15.16 range, and at most
/// [`RSP_MAX_SEGS`] segments ([`rsp_split`]). Walks the mesh: call it once;
/// the N64 renderer bakes an RSP copy only for these.
pub fn rsp_mesh_supported(mesh: &Mesh) -> bool {
    rsp_mesh_check(mesh).is_ok()
}

/// Why a draw stays off the N64's RSP path ([`rsp_check`]): the first rule
/// of [`rsp_eligible`] it fails, in the order the rules are tested.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum RspReject {
    // The mesh (decided once per mesh).
    /// A skeleton (skinned or rigid-animated) mesh.
    Skinned,
    /// UVs past 32 repeats (the overlay reads them as s5.10).
    TexturedMesh,
    /// Smooth skinning weights.
    Blended,
    /// Vertex alpha below 255.
    TranslucentMesh,
    /// Normals that aren't unit length.
    NormalsNotUnit,
    /// No vertices.
    Empty,
    /// A position past ±16384 (the overlay's fixed point).
    TooLarge,
    /// More vertex segments than the overlay takes.
    TooManySegments,
    // The draw.
    /// Fog on a draw the CPU path would split (long edges inside the
    /// fog band, [`rsp_fog_check`]): the overlay doesn't split.
    Fog,
    /// A tint with alpha below 255, or an additive draw
    /// ([`Blend::Add`](crate::Blend::Add)): blending needs the CPU path's
    /// order and the RDP's blend modes.
    Translucent,
    /// A textured draw the CPU path would split (an edge spanning
    /// [`DEPTH_SPLIT`] of view depth: it splits every textured draw).
    Textured,
    /// A palette on a water surface with color slots: the colored and
    /// textured overlays recolor slots (`TrinoCmd_DrawPal`, GitHub #122),
    /// the water overlay has no IMEM left for it.
    Palette,
    /// No bounding sphere.
    NoBounds,
    /// Wholly outside the guard band: culled (invisible work).
    Offscreen,
    /// A vertex is past the near plane (needs clipping).
    NearPlane,
    /// A vertex is past the RSP band (needs guard-band clipping; the
    /// bounding sphere crossing it is checked vertex by vertex first).
    ClipBand,
    /// Past `RSP_MAX_DEPTH`.
    TooFar,
    /// An axis scale past `RSP_MAX_SCALE`.
    TooScaled,
    /// `Shading::Flat` on a mesh too big for a flat copy.
    Flat,
    /// Lit with a matrix that isn't rotation + uniform scale (a shear, or
    /// an uneven scale on a mesh with sloped normals).
    NonUniformScale,
    /// A local light reaches it ([`crate::light`]): the overlay only knows
    /// the global light.
    LocalLight,
    /// Lit under a two-color ambient or a rim light ([`Light::ground`],
    /// [`Light::rim`]): the overlay knows one ambient color.
    LightTerms,
    /// A water surface ([`crate::water`]): the CPU T&L displaces it.
    Water,
    /// A camera whose near plane is not [`NEAR_PLANE`]: the overlay bakes
    /// `NEAR_PLANE * 0x7FFF` into its z-buffer constant, so the CPU T&L
    /// draws everything under such a camera.
    CustomNear,
    /// A decal ([`crate::DrawFlags::DECAL`]): the CPU T&L moves its depth
    /// toward the camera by its slope on screen; the overlay has no bias.
    Decal,
}

impl RspReject {
    /// A few words for tools (the editor's budget HUD).
    pub const fn label(self) -> &'static str {
        match self {
            RspReject::Skinned => "skinned mesh",
            RspReject::TexturedMesh => "UVs out of range",
            RspReject::Blended => "smooth skinning",
            RspReject::TranslucentMesh => "translucent vertices",
            RspReject::NormalsNotUnit => "normals not unit",
            RspReject::Empty => "empty mesh",
            RspReject::TooLarge => "mesh too large",
            RspReject::TooManySegments => "too many segments",
            RspReject::Fog => "fog needing splits",
            RspReject::Translucent => "translucent tint",
            RspReject::Textured => "texture needing splits",
            RspReject::Palette => "palette on water",
            RspReject::NoBounds => "no bounds",
            RspReject::Offscreen => "off screen",
            RspReject::NearPlane => "crosses the near plane",
            RspReject::ClipBand => "needs clipping",
            RspReject::TooFar => "too far",
            RspReject::TooScaled => "scale too big",
            RspReject::Flat => "flat shading (too many faces)",
            RspReject::NonUniformScale => "sheared or uneven scale",
            RspReject::LocalLight => "local light",
            RspReject::LightTerms => "sky/ground or rim light",
            RspReject::Water => "water surface",
            RspReject::CustomNear => "custom near plane",
            RspReject::Decal => "decal",
        }
    }
}

/// [`rsp_mesh_supported`] with the reason a mesh can never use the RSP.
pub fn rsp_mesh_check(mesh: &Mesh) -> Result<(), RspReject> {
    rsp_mesh_check_as(mesh, false)
}

/// [`rsp_mesh_check`] for a water surface's copy (`rsp_trino_water`): its
/// vertex alpha is the water's translucency, and it is shaded from its
/// displaced normals, not its own.
pub fn rsp_water_mesh_check(mesh: &Mesh) -> Result<(), RspReject> {
    if !mesh.has_uvs() {
        return Err(RspReject::Water);
    }
    rsp_mesh_check_as(mesh, true)
}

fn rsp_mesh_check_as(mesh: &Mesh, water: bool) -> Result<(), RspReject> {
    if mesh.joint_count() != 0 {
        return Err(RspReject::Skinned);
    }
    // The overlay reads UVs as s5.10: within 32 repeats either way.
    if mesh.has_uvs()
        && !(0..mesh.vertex_count).all(|i| {
            let t = mesh.uv(i);
            t.x.abs() < 31.9 && t.y.abs() < 31.9
        })
    {
        return Err(RspReject::TexturedMesh);
    }
    if mesh.has_blend() {
        return Err(RspReject::Blended);
    }
    if !mesh.opaque && !water {
        return Err(RspReject::TranslucentMesh);
    }
    if !mesh.unit_normals && !water {
        return Err(RspReject::NormalsNotUnit);
    }
    if mesh.vertex_count == 0 {
        return Err(RspReject::Empty);
    }
    if !mesh.positions.iter().all(|p| {
        let p = vec3_of(p);
        p.x.abs() < 16_384.0 && p.y.abs() < 16_384.0 && p.z.abs() < 16_384.0
    }) {
        return Err(RspReject::TooLarge);
    }
    if !(1..=RSP_MAX_SEGS).contains(&rsp_split(mesh, &mut |_, _| {})) {
        return Err(RspReject::TooManySegments);
    }
    Ok(())
}

/// What the N64's RSP T&L path needs for one draw ([`rsp_eligible`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RspDraw {
    /// Unit vector toward the light in model space (zero for `Unlit`).
    pub light: Vec3,
    /// Ambient term (1.0 for `Unlit`).
    pub ambient: f32,
    /// Back-face culling (off for double-sided draws: the overlay then
    /// draws back faces with the front faces' lighting, like the CPU path).
    pub cull_back: bool,
}

/// The per-channel lighting of an RSP draw ([`rsp_color`]): a vertex's
/// color is `color · tint · (ambient + diffuse · max(0, n · l))`, then
/// `+ emissive`, saturating — [`tessellate`]'s formula.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RspColor {
    pub ambient: [f32; 3],
    pub diffuse: [f32; 3],
    pub emissive: [u8; 3],
    /// Fog ([`RspFog::OFF`] without): the overlay blends each vertex toward
    /// its color by view depth, after the emissive add, alpha kept.
    pub fog: RspFog,
}

/// The light's distance fog as an RSP draw applies it ([`RspColor::fog`]).
/// A flag, not an `Option`: every field stays initialized. The compiler
/// hoists float math out of a `match` on an `Option` (an LLVM speculation),
/// and the N64's FPU traps on the denormals an unset `None` payload can
/// hold (seen in ares: "Invalid floating point value (denormal)").
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RspFog {
    pub on: bool,
    pub color: [u8; 3],
    pub near: f32,
    pub far: f32,
}

impl RspFog {
    /// No fog.
    pub const OFF: RspFog = RspFog {
        on: false,
        color: [0; 3],
        near: 0.0,
        far: 1.0,
    };
}

/// Whether the N64 backend may send this draw to its RSP overlay
/// (`crates/platform-n64/shim/rsp_trino.S`) instead of [`tessellate`]: the
/// overlay has no clipping, splitting, flat shading or textures, so the
/// draw must need none of them (colored lights, emissive, double-sided
/// draws and fog that needs no split it does: [`rsp_fog_check`]). Its whole
/// bounding sphere must be inside the RSP band and past the near plane, or
/// failing that every one of its vertices ([`rsp_hull_check`]), so no
/// triangle could have been clipped. A palette on a mesh with color slots
/// takes the colored overlay's palette command ([`rsp_palette`]). Only for meshes
/// [`rsp_mesh_supported`] accepted (checked once; this runs per draw). It
/// lives in the core so host tests can predict the console's work split
/// exactly (`perf_budget`).
pub fn rsp_eligible(
    ctx: &TnlContext,
    mesh: &Mesh,
    model: &Mat34,
    params: &ModelParams,
) -> Option<RspDraw> {
    rsp_eligible_mv(ctx, mesh, model, &ctx.view.mul(model), params)
}

/// The view-space sphere tests of [`rsp_eligible`]: center `c` (view
/// space) and squared radius `r2` wholly inside the RSP band, past NEAR and
/// under `RSP_MAX_DEPTH`, and not wholly outside the guard band.
pub fn rsp_band(ctx: &TnlContext, c: Vec3, r2: f32) -> bool {
    rsp_band_check(ctx, c, r2).is_ok()
}

/// [`rsp_band`] with the reason a sphere fails it.
pub fn rsp_band_check(ctx: &TnlContext, c: Vec3, r2: f32) -> Result<(), RspReject> {
    // The overlay's depth constant is `NEAR_PLANE`'s (`rsp_trino.S`,
    // `VIEW_OFFSET`): under another near plane its z would not match the
    // CPU path's, and geometry of the two kinds would depth-fight.
    if ctx.near.to_bits() != NEAR.to_bits() {
        return Err(RspReject::CustomNear);
    }
    let inside = |d: f32, k: f32| d > 0.0 && d * d > r2 * k;
    let abs = |v: f32| if v < 0.0 { -v } else { v };
    // Wholly outside the guard band: the CPU path culls it for ~13 µs —
    // never ship invisible work to the overlay.
    let outside = |d: f32, k: f32| d < 0.0 && d * d > r2 * k;
    let (gx, gy) = (ctx.lim_x, ctx.lim_y);
    if outside(gx * c.z - abs(c.x), gx * gx + 1.0) || outside(gy * c.z - abs(c.y), gy * gy + 1.0) {
        return Err(RspReject::Offscreen);
    }
    let band = RSP_BAND / GUARD;
    let (lx, ly) = (ctx.lim_x * band, ctx.lim_y * band);
    // The overlay's clip coordinates are s15.16 (|v| < 32768): x reaches
    // ~RSP_BAND × the view depth inside the band. Keep the whole sphere
    // under RSP_MAX_DEPTH.
    if !inside(c.z - ctx.near, 1.0) {
        return Err(RspReject::NearPlane);
    }
    if !(inside(lx * c.z - abs(c.x), lx * lx + 1.0) && inside(ly * c.z - abs(c.y), ly * ly + 1.0)) {
        return Err(RspReject::ClipBand);
    }
    if !inside(RSP_MAX_DEPTH - c.z, 1.0) {
        return Err(RspReject::TooFar);
    }
    Ok(())
}

/// Every vertex of `mesh` through `mv` (view space) past NEAR, inside the
/// RSP band and short of [`RSP_MAX_DEPTH`]: then no triangle can need
/// clipping (a triangle is its vertices' hull, and each limit is a plane).
/// [`rsp_check`] asks this only when the bounding sphere fails the band,
/// so the per-vertex cost is paid by the few draws it rescues from the CPU.
pub fn rsp_hull_inside(ctx: &TnlContext, mesh: &Mesh, mv: &Mat34) -> bool {
    rsp_hull_check(ctx, mesh, mv).is_ok()
}

/// [`rsp_hull_inside`] with the first vertex's reason (near plane, band,
/// depth).
pub fn rsp_hull_check(ctx: &TnlContext, mesh: &Mesh, mv: &Mat34) -> Result<(), RspReject> {
    let band = RSP_BAND / GUARD;
    let (lx, ly) = (ctx.lim_x * band, ctx.lim_y * band);
    // A submesh's draw holds its own vertices only: the others don't count.
    let by_index = !mesh.submeshes.is_empty();
    let n = if by_index {
        mesh.index_count
    } else {
        mesh.positions.len()
    };
    for i in 0..n {
        let at = if by_index { mesh.index(i) as usize } else { i };
        let v = mv.transform_point(mesh.position(at));
        let (ax, ay) = (
            if v.x < 0.0 { -v.x } else { v.x },
            if v.y < 0.0 { -v.y } else { v.y },
        );
        if v.z <= ctx.near {
            return Err(RspReject::NearPlane);
        }
        if lx * v.z <= ax || ly * v.z <= ay {
            return Err(RspReject::ClipBand);
        }
        if v.z >= RSP_MAX_DEPTH {
            return Err(RspReject::TooFar);
        }
    }
    Ok(())
}

/// What an RSP draw keeps when only the camera's **translation** changes
/// (a pan or a zoom along the view axis: same view rotation and focal).
/// With the view's new translation column `t`, the draw's `view · model`
/// translation is `s[r] + t[r]` and its bound center `q[r] + (s[r] + t[r])`
/// — the very operations, in the same order, as [`Mat34::mul`] and
/// [`Mat34::transform_point`], so a backend that patches a remembered draw
/// gets the bits a full recompute would ([`rsp_band`] then decides again).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RspPan {
    pub s: [f32; 3],
    pub q: [f32; 3],
    pub r2: f32,
}

impl RspPan {
    /// The parts of drawing `mesh` with `model` under `view` (whose
    /// `view.mul(model)` is `mv`).
    pub fn new(view: &Mat34, mv: &Mat34, mesh: &Mesh, model: &Mat34) -> Option<RspPan> {
        let (c, r) = mesh.bounds()?;
        let (v, m, w) = (&view.m, &model.m, &mv.m);
        let s = model.axis_scales_sq();
        let r2 = r * r * s.x.max(s.y).max(s.z);
        Some(RspPan {
            s: core::array::from_fn(|i| v[i][0] * m[0][3] + v[i][1] * m[1][3] + v[i][2] * m[2][3]),
            q: core::array::from_fn(|i| w[i][0] * c.x + w[i][1] * c.y + w[i][2] * c.z),
            r2,
        })
    }

    /// The draw's `view · model` translation column under a view whose
    /// translation column is `t`.
    pub fn translation(&self, t: [f32; 3]) -> [f32; 3] {
        core::array::from_fn(|i| self.s[i] + t[i])
    }

    /// The draw's bound center (view space) for translation column `mt`
    /// ([`RspPan::translation`]).
    pub fn center(&self, mt: [f32; 3]) -> Vec3 {
        Vec3::new(self.q[0] + mt[0], self.q[1] + mt[1], self.q[2] + mt[2])
    }
}

/// [`rsp_eligible`] with the draw's `view · model` product already made
/// (`mv`): a backend that needs it for the draw itself computes it once
/// (on the N64 a 3×4 product is ~8 µs). Same arithmetic, same answers.
pub fn rsp_eligible_mv(
    ctx: &TnlContext,
    mesh: &Mesh,
    model: &Mat34,
    mv: &Mat34,
    params: &ModelParams,
) -> Option<RspDraw> {
    rsp_check_mv(ctx, mesh, model, mv, params).ok()
}

/// [`rsp_eligible`] with the reason a draw stays on the CPU (the draw's
/// rules; the mesh's are [`rsp_mesh_check`]).
pub fn rsp_check(
    ctx: &TnlContext,
    mesh: &Mesh,
    model: &Mat34,
    params: &ModelParams,
) -> Result<RspDraw, RspReject> {
    rsp_check_mv(ctx, mesh, model, &ctx.view.mul(model), params)
}

/// [`rsp_eligible_mv`] with the reason. [`ModelParams::shadow`] plays no
/// part: the shadow is a draw of its own (`crate::shadow`), the caster's
/// command is the same with or without it.
pub fn rsp_check_mv(
    ctx: &TnlContext,
    mesh: &Mesh,
    model: &Mat34,
    mv: &Mat34,
    params: &ModelParams,
) -> Result<RspDraw, RspReject> {
    if params.water.is_some() {
        return rsp_water_check(ctx, mesh, model, mv, params);
    }
    if params.tint.a < 255 || params.blend != crate::render::Blend::Alpha {
        return Err(RspReject::Translucent);
    }
    if params.flags.decal() {
        return Err(RspReject::Decal);
    }
    let (c, r) = mesh.bounds().ok_or(RspReject::NoBounds)?;
    let c = mv.transform_point(c);
    let s = model.axis_scales_sq();
    let smax = s.x.max(s.y).max(s.z);
    let r2 = r * r * smax;
    // The overlay's matrix entries (axis scale) must stay in range.
    match rsp_band_check(ctx, c, r2) {
        Ok(()) => {}
        // The sphere reaches past the near plane or the band, but the
        // vertices themselves may all be inside: a big flat tile under the
        // camera, whose sphere is far rounder than what's on screen.
        Err(RspReject::ClipBand | RspReject::NearPlane) => rsp_hull_check(ctx, mesh, mv)?,
        Err(e) => return Err(e),
    }
    // Lit by a local light: only the CPU T&L adds those.
    if ctx.n_locals > 0 && params.shading != Shading::Unlit && ctx.lights_touch(c, r2) {
        return Err(RspReject::LocalLight);
    }
    // A two-color ambient or a rim light: the CPU T&L's lit copy too.
    if ctx.terms && params.shading != Shading::Unlit {
        return Err(RspReject::LightTerms);
    }
    if smax >= RSP_MAX_SCALE * RSP_MAX_SCALE {
        return Err(RspReject::TooScaled);
    }
    // Textured: the CPU path splits every textured draw ([`split_policy`]).
    if mesh.has_uvs() && !short_edges(mesh, mv) {
        return Err(RspReject::Textured);
    }
    if ctx.fog_on {
        rsp_fog_check(ctx, mesh, mv, c.z, r2, true)?;
    }
    let cull_back = !params.double_sided;
    match params.shading {
        Shading::Unlit => Ok(RspDraw {
            light: Vec3::ZERO,
            ambient: 1.0,
            cull_back,
        }),
        Shading::Gouraud => Ok(RspDraw {
            light: model_space_light(mesh, model, ctx.ldir).ok_or(RspReject::NonUniformScale)?
                * -1.0,
            ambient: ctx.light.ambient,
            cull_back,
        }),
        // Each face lit by its own normal: the mesh's flat copy.
        Shading::Flat if rsp_flat_segments(mesh) > RSP_MAX_SEGS => Err(RspReject::Flat),
        Shading::Flat => Ok(RspDraw {
            light: flat_space_light(model, ctx.ldir).ok_or(RspReject::NonUniformScale)? * -1.0,
            ambient: ctx.light.ambient,
            cull_back,
        }),
    }
}

/// The per-channel terms an RSP draw ([`rsp_check`] accepted it) needs
/// under a colored or dimmed light, with an emissive color or in fog;
/// `None` for the common white, non-emissive, fog-free draw, which one
/// light intensity (`RspDraw::ambient`) describes. Apart from `rsp_check`
/// on purpose: the N64's hot path and its `RspDraw` stay exactly what they
/// were (their size and code layout move whole scenes, measured).
#[inline]
pub fn rsp_color(ctx: &TnlContext, params: &ModelParams) -> Option<RspColor> {
    let e = params.emissive;
    if e.r | e.g | e.b == 0 && !ctx.fog_on && (ctx.white || params.shading == Shading::Unlit) {
        return None;
    }
    Some(rsp_color_terms(ctx, params))
}

/// [`rsp_color`]'s terms for any draw, the white ones too: what the
/// textured overlay (always per channel) takes.
#[cold]
#[inline(never)]
pub fn rsp_color_terms(ctx: &TnlContext, params: &ModelParams) -> RspColor {
    let e = params.emissive;
    let a = ctx.light.ambient;
    let f = ctx.light.fog;
    let fog = match ctx.fog_on {
        true => RspFog {
            on: true,
            color: [f.color.r, f.color.g, f.color.b],
            near: f.near,
            far: f.far,
        },
        false => RspFog::OFF,
    };
    match params.shading {
        Shading::Unlit => RspColor {
            ambient: [1.0; 3],
            diffuse: [0.0; 3],
            emissive: [e.r, e.g, e.b],
            fog,
        },
        _ => RspColor {
            ambient: core::array::from_fn(|i| a * ctx.ac[i]),
            diffuse: core::array::from_fn(|i| (1.0 - a) * ctx.lc[i]),
            emissive: [e.r, e.g, e.b],
            fog,
        },
    }
}

/// The palette an RSP draw recolors its mesh's color slots with: the draw's
/// [`ModelParams::palette`] when the mesh has slots, else `None` (a palette
/// on a mesh without slots changes nothing). The N64 sends such a draw
/// through the colored or textured overlay's palette command (GitHub #122):
/// each vertex's color times its slot's entry, as [`tessellate`] does
/// before tint and lighting.
#[inline]
pub fn rsp_palette(mesh: &Mesh, params: &ModelParams) -> Option<crate::Palette> {
    params.palette.filter(|_| mesh.has_slots())
}

/// Whether the RSP may fog a draw ([`rsp_check`] under fog): the overlay
/// fogs per vertex like [`tessellate`] but never splits, so it takes only
/// draws the CPU path wouldn't split either ([`split_policy`],
/// [`fog_split_band`]) — the same triangles, the same per-vertex colors.
/// That holds when the bounding sphere (view depth `cz`, squared radius
/// `r2`) lies wholly before the fog's start or past its end (every edge
/// keeps one factor), or when no edge of the mesh can span
/// [`DEPTH_SPLIT`] of view depth: an edge `e` spans `r · e` of depth, with
/// `r` the depth row of `mv` (the draw's `view · model`), and
/// `|r · e| <= |r| |e|` keeps it under the limit when the longest edge does.
#[cold]
#[inline(never)]
fn rsp_fog_check(
    ctx: &TnlContext,
    mesh: &Mesh,
    mv: &Mat34,
    cz: f32,
    r2: f32,
    exact: bool,
) -> Result<(), RspReject> {
    let fog = ctx.light.fog;
    // A little margin over the sphere: vertex depths round on their own.
    let clear = |d: f32| d > 0.0 && d * d > r2 * 1.0001 + 1e-4;
    if clear(fog.near - cz) || clear(cz - fog.far) {
        return Ok(());
    }
    // Opaque and untextured: only edges inside the fog's band split
    // (`fog_split_band`); otherwise every long edge does.
    let band = (!mesh.has_uvs() && mesh.opaque).then_some((fog.near, fog.far));
    if short_edges_in(mesh, mv, 0.0, band, exact) {
        return Ok(());
    }
    Err(RspReject::Fog)
}

/// The N64's water overlay (`rsp_trino_water`) for a water draw: it
/// displaces (the swell on the RSP, the ripples from the CPU), lights,
/// adds the Fresnel sky and the glint, fogs and textures each vertex as
/// the CPU path does, so it takes the draws that path would neither clip
/// nor split. The vertices move by up to the swell's and the ripples'
/// heights (`margin`): the sphere grows by it, and the edge rule keeps that
/// much more room. A textured surface only (the river; an untextured one
/// stays on the CPU).
#[cold]
#[inline(never)]
fn rsp_water_check(
    ctx: &TnlContext,
    mesh: &Mesh,
    model: &Mat34,
    mv: &Mat34,
    params: &ModelParams,
) -> Result<RspDraw, RspReject> {
    let Some(w) = params.water else {
        return Err(RspReject::Water);
    };
    if !mesh.has_uvs() {
        return Err(RspReject::Water);
    }
    if params.palette.is_some() && mesh.has_slots() {
        return Err(RspReject::Palette);
    }
    let margin = rsp_water_margin(ctx, &w);
    let (c, r) = mesh.bounds().ok_or(RspReject::NoBounds)?;
    let c = mv.transform_point(c);
    let s = model.axis_scales_sq();
    let smax = s.x.max(s.y).max(s.z);
    let r = crate::math3d::sqrt(r * r * smax) + margin;
    let r2 = r * r;
    match rsp_band_check(ctx, c, r2) {
        Ok(()) => {}
        Err(RspReject::ClipBand | RspReject::NearPlane) => {
            // Every vertex, raised and lowered by the margin (world Y).
            let up = Vec3::new(ctx.view.m[0][1], ctx.view.m[1][1], ctx.view.m[2][1]) * margin;
            let band = RSP_BAND / GUARD;
            let (lx, ly) = (ctx.lim_x * band, ctx.lim_y * band);
            for p in mesh.positions {
                let v = mv.transform_point(vec3_of(p));
                for q in [v + up, v - up] {
                    if q.z <= ctx.near {
                        return Err(RspReject::NearPlane);
                    }
                    if lx * q.z <= q.x.abs() || ly * q.z <= q.y.abs() {
                        return Err(RspReject::ClipBand);
                    }
                    if q.z >= RSP_MAX_DEPTH {
                        return Err(RspReject::TooFar);
                    }
                }
            }
        }
        Err(e) => return Err(e),
    }
    if ctx.n_locals > 0 && params.shading != Shading::Unlit && ctx.lights_touch(c, r2) {
        return Err(RspReject::LocalLight);
    }
    if smax >= RSP_MAX_SCALE * RSP_MAX_SCALE {
        return Err(RspReject::TooScaled);
    }
    // Translucent and textured: the CPU splits long edges. Two ends move
    // apart by at most twice the margin along the view's depth.
    if !short_edges_by(mesh, mv, 2.0 * margin) {
        return Err(RspReject::Water);
    }
    Ok(RspDraw {
        // World space: the overlay lights the displaced world normal.
        light: ctx.ldir * -1.0,
        ambient: if params.shading == Shading::Unlit {
            1.0
        } else {
            ctx.light.ambient
        },
        cull_back: !params.double_sided,
    })
}

/// How far a water draw's vertices may move from rest (the swell and the
/// ripples' crests, plus a centimetre): the room [`rsp_check`] keeps for
/// them. Rounded up to 1/32, so a backend may remember its answer while
/// the ripples decay within one step (the N64's water memo).
pub fn rsp_water_margin(ctx: &TnlContext, w: &crate::water::Water) -> f32 {
    let reach: f32 = ctx
        .water()
        .ripples()
        .iter()
        .map(|r| r.strength * r.decay())
        .fold(0.0, f32::max);
    margin_step(w.wave_amplitude * 1.45 + reach * w.ripple_responsiveness.abs() + 0.01)
}

/// `m` rounded up to the next 1/32.
fn margin_step(m: f32) -> f32 {
    let q = m * 32.0;
    let i = crate::math3d::to_i32(q) as f32;
    (if i < q { i + 1.0 } else { i }) * (1.0 / 32.0)
}

/// No edge of `mesh` can span [`DEPTH_SPLIT`] of view depth under `mv`: an
/// edge `e` spans `r · e`, with `r` the depth row, and `|r · e| <= |r| |e|`.
/// The CPU path would then split nothing ([`split_policy`]).
#[cold]
#[inline(never)]
fn short_edges(mesh: &Mesh, mv: &Mat34) -> bool {
    short_edges_by(mesh, mv, 0.0)
}

/// [`short_edges`] with `slack` of view depth to spare.
fn short_edges_by(mesh: &Mesh, mv: &Mat34, slack: f32) -> bool {
    short_edges_in(mesh, mv, slack, None, true)
}

/// [`short_edges_by`] where an edge wholly before `band`'s start or past
/// its end doesn't count ([`fog_split_band`]: the CPU path doesn't split
/// it). The bounds first (the longest edge, then per axis); when they fail,
/// edge by edge, as the CPU path decides: a mesh with a few long edges
/// that no view stretches past [`DEPTH_SPLIT`] (a doorway, a ramp) still
/// takes the RSP. That walk costs a transform per corner: the N64 runs it
/// once per camera (the draw memo).
fn short_edges_in(
    mesh: &Mesh,
    mv: &Mat34,
    slack: f32,
    band: Option<(f32, f32)>,
    exact: bool,
) -> bool {
    let limit = DEPTH_SPLIT * 0.999 - slack;
    let r = mv.m[2];
    let stretch2 = r[0] * r[0] + r[1] * r[1] + r[2] * r[2];
    if mesh.max_edge2 * stretch2 <= limit * limit {
        return true;
    }
    // Per axis: |r · e| <= sum |r_k| max |e_k| (a tall thin edge, a pillar's
    // side, seen from above).
    let b = mesh.edge_box;
    if r[0].abs() * b.x + r[1].abs() * b.y + r[2].abs() * b.z <= limit {
        return true;
    }
    exact && split_free(mesh, mv, limit, band)
}

/// No edge of `mesh` under `mv` spans more than `limit` of view depth,
/// leaving out the edges wholly on one side of `band` (with a millimetre
/// of slack for the CPU path's own rounding).
#[cold]
#[inline(never)]
fn split_free(mesh: &Mesh, mv: &Mat34, limit: f32, band: Option<(f32, f32)>) -> bool {
    let r = mv.m[2];
    let depth = |i: u16| {
        let p = mesh.position(i as usize);
        r[0] * p.x + r[1] * p.y + r[2] * p.z + r[3]
    };
    let outside = |a: f32, b: f32| match band {
        Some((n, f)) => (a < n - 1e-3 && b < n - 1e-3) || (a > f + 1e-3 && b > f + 1e-3),
        None => false,
    };
    (0..mesh.index_count / 3).all(|t| {
        let z = [0, 1, 2].map(|k| depth(mesh.index(3 * t + k)));
        [(0, 1), (1, 2), (2, 0)].iter().all(|&(a, b)| {
            let d = z[a] - z[b];
            outside(z[a], z[b]) || (if d < 0.0 { -d } else { d }) <= limit
        })
    })
}

/// [`rsp_split`] of one joint's triangles: a rigid mesh's part
/// ([`rsp_rigid_check`]). Every triangle of a rigid mesh lies on one joint,
/// so a part is the triangles whose first vertex follows `joint`.
pub fn rsp_part_split(mesh: &Mesh, joint: usize, emit: &mut RspSegmentFn) -> usize {
    rsp_split_where(mesh, &|t| mesh.joint_of(t[0] as usize) == joint, emit)
}

/// Can the N64's RSP draw this skinned mesh as one draw per joint (its
/// parts, each a static mesh moved by its joint's matrix)? A rigid
/// skeleton (no smooth skinning), untextured, opaque, unit normals, every
/// triangle on one joint, and each part within [`RSP_MAX_SEGS`] segments.
/// Walks the mesh: call it once (the N64 bakes the parts at register).
pub fn rsp_rigid_check(mesh: &Mesh) -> Result<(), RspReject> {
    if mesh.joint_count() == 0 || mesh.has_blend() {
        return Err(RspReject::Blended);
    }
    // A wide skeleton (the PC and Web tier, issue #178) has more joints
    // than the console's parts table: it stays on the CPU T&L.
    if mesh.joint_count() > MAX_JOINTS {
        return Err(RspReject::Skinned);
    }
    if mesh.has_uvs() {
        return Err(RspReject::TexturedMesh);
    }
    if !mesh.opaque {
        return Err(RspReject::TranslucentMesh);
    }
    if !mesh.unit_normals {
        return Err(RspReject::NormalsNotUnit);
    }
    if mesh.vertex_count == 0 {
        return Err(RspReject::Empty);
    }
    if !mesh.positions.iter().all(|p| {
        let p = vec3_of(p);
        p.x.abs() < 16_384.0 && p.y.abs() < 16_384.0 && p.z.abs() < 16_384.0
    }) {
        return Err(RspReject::TooLarge);
    }
    for t in 0..mesh.index_count / 3 {
        let j = mesh.joint_of(mesh.index(3 * t) as usize);
        if (1..3).any(|k| mesh.joint_of(mesh.index(3 * t + k) as usize) != j) {
            return Err(RspReject::Skinned);
        }
    }
    for j in 0..mesh.joint_count() {
        if rsp_part_split(mesh, j, &mut |_, _| {}) > RSP_MAX_SEGS {
            return Err(RspReject::TooManySegments);
        }
    }
    Ok(())
}

/// The bounding sphere of joint `j`'s part in bind pose (`None`: the joint
/// has no triangle): its vertices' box center and farthest distance. The
/// N64 computes it once per mesh; the host predictors call it per draw,
/// the same operations.
pub fn rsp_part_bounds(mesh: &Mesh, j: usize) -> Option<(Vec3, f32)> {
    let mut lo = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut hi = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    let mut any = false;
    let in_part = |i: usize| mesh.joint_of(i) == j;
    for t in 0..mesh.index_count / 3 {
        let i = mesh.index(3 * t) as usize;
        if !in_part(i) {
            continue;
        }
        for k in 0..3 {
            let p = mesh.position(mesh.index(3 * t + k) as usize);
            lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
            hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
            any = true;
        }
    }
    if !any {
        return None;
    }
    let c = (lo + hi) * 0.5;
    let mut r2 = 0.0f32;
    for i in 0..mesh.vertex_count {
        if in_part(i) {
            let d = mesh.position(i) - c;
            r2 = r2.max(d.dot(d));
        }
    }
    Some((c, crate::math3d::sqrt(r2) * 1.0001 + 1e-4))
}

/// One part of a rigid draw on the RSP ([`rsp_rigid_draws`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RspPart {
    /// The joint whose triangles it draws.
    pub joint: usize,
    /// Model matrix of the part: the draw's model times the joint's skin.
    pub model: Mat34,
    /// `view · model`.
    pub mv: Mat34,
    pub draw: RspDraw,
}

/// A rigid skinned draw ([`rsp_rigid_check`] accepted its mesh) as RSP
/// parts, one per joint on screen: each part must pass the static draw's
/// rules ([`rsp_check`]) with its own sphere (`bounds[j]`, from
/// [`rsp_part_bounds`]) and its own vertices, or the whole draw stays on
/// the CPU (the T&L draws a mesh whole). Parts wholly off screen are left
/// out. `joints` are the skinning matrices of `params.anim`
/// ([`Mesh::pose`]). Writes the parts into `out`, returns how many.
#[allow(clippy::too_many_arguments)]
pub fn rsp_rigid_draws(
    ctx: &TnlContext,
    mesh: &Mesh,
    model: &Mat34,
    params: &ModelParams,
    joints: &[Mat34; MAX_JOINTS],
    bounds: &[Option<(Vec3, f32)>],
    out: &mut [RspPart; MAX_JOINTS],
) -> Result<usize, RspReject> {
    if params.water.is_some() {
        return Err(RspReject::Water);
    }
    if params.tint.a < 255 || params.blend != crate::render::Blend::Alpha {
        return Err(RspReject::Translucent);
    }
    if params.flags.decal() {
        return Err(RspReject::Decal);
    }
    if params.texture.is_some() {
        return Err(RspReject::Textured);
    }
    let mut n = 0;
    for (j, b) in bounds.iter().enumerate().take(mesh.joint_count()) {
        let Some((c, r)) = *b else { continue };
        let m = model.mul(&joints[j]);
        let mv = ctx.view.mul(&m);
        match rsp_part_check(ctx, mesh, j, &m, &mv, params, c, r) {
            Ok(draw) => {
                out[n] = RspPart {
                    joint: j,
                    model: m,
                    mv,
                    draw,
                };
                n += 1;
            }
            Err(RspReject::Offscreen) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// [`rsp_check_mv`]'s draw rules for part `j` of a rigid mesh, whose
/// bind-pose sphere is `c`, `r` and whose matrices are `model`, `mv`.
#[allow(clippy::too_many_arguments)]
fn rsp_part_check(
    ctx: &TnlContext,
    mesh: &Mesh,
    j: usize,
    model: &Mat34,
    mv: &Mat34,
    params: &ModelParams,
    c: Vec3,
    r: f32,
) -> Result<RspDraw, RspReject> {
    let c = mv.transform_point(c);
    let s = model.axis_scales_sq();
    let smax = s.x.max(s.y).max(s.z);
    let r2 = r * r * smax;
    match rsp_band_check(ctx, c, r2) {
        Ok(()) => {}
        Err(RspReject::ClipBand | RspReject::NearPlane) => {
            let band = RSP_BAND / GUARD;
            let (lx, ly) = (ctx.lim_x * band, ctx.lim_y * band);
            for i in (0..mesh.vertex_count).filter(|&i| mesh.joint_of(i) == j) {
                let v = mv.transform_point(mesh.position(i));
                if v.z <= ctx.near {
                    return Err(RspReject::NearPlane);
                }
                if lx * v.z <= v.x.abs() || ly * v.z <= v.y.abs() {
                    return Err(RspReject::ClipBand);
                }
                if v.z >= RSP_MAX_DEPTH {
                    return Err(RspReject::TooFar);
                }
            }
        }
        Err(e) => return Err(e),
    }
    if ctx.n_locals > 0 && params.shading != Shading::Unlit && ctx.lights_touch(c, r2) {
        return Err(RspReject::LocalLight);
    }
    if ctx.terms && params.shading != Shading::Unlit {
        return Err(RspReject::LightTerms);
    }
    if smax >= RSP_MAX_SCALE * RSP_MAX_SCALE {
        return Err(RspReject::TooScaled);
    }
    if ctx.fog_on {
        // Bounds only: a part moves every frame, and the edge walk of the
        // exact rule is for draws the backend remembers.
        rsp_fog_check(ctx, mesh, mv, c.z, r2, false)?;
    }
    let cull_back = !params.double_sided;
    let light = match params.shading {
        Shading::Unlit => Vec3::ZERO,
        Shading::Gouraud => {
            model_space_light(mesh, model, ctx.ldir).ok_or(RspReject::NonUniformScale)? * -1.0
        }
        Shading::Flat => {
            // The part's flat copy holds its faces in chunks of
            // RSP_FLAT_SEG_TRIS. Counted only when the whole mesh would not
            // fit: this runs per part per frame on the N64.
            if rsp_flat_segments(mesh) > RSP_MAX_SEGS {
                let faces = (0..mesh.index_count / 3)
                    .filter(|&t| mesh.joint_of(mesh.index(3 * t) as usize) == j)
                    .count();
                if faces.div_ceil(RSP_FLAT_SEG_TRIS) > RSP_MAX_SEGS {
                    return Err(RspReject::Flat);
                }
            }
            flat_space_light(model, ctx.ldir).ok_or(RspReject::NonUniformScale)? * -1.0
        }
    };
    let ambient = if params.shading == Shading::Unlit {
        1.0
    } else {
        ctx.light.ambient
    };
    Ok(RspDraw {
        light,
        ambient,
        cull_back,
    })
}

/// How the N64 draws `mesh` with `model` and `params`: RSP commands and
/// their source triangles (a static mesh: one; a rigid skinned mesh: one
/// per joint on screen, possibly none), or the rule that keeps it on the
/// CPU. What the host predictors (`perf_budget`, `scene budget`, the PC's
/// N64 estimate) count, the N64 renderer's split.
pub fn rsp_plan(
    ctx: &TnlContext,
    mesh: &Mesh,
    model: &Mat34,
    params: &ModelParams,
) -> Result<(u32, u32), RspReject> {
    if mesh.joint_count() == 0 {
        match params.water {
            Some(_) => rsp_water_mesh_check(mesh)?,
            None => rsp_mesh_check(mesh)?,
        }
        rsp_check(ctx, mesh, model, params)?;
        return Ok((1, (mesh.index_count / 3) as u32));
    }
    rsp_rigid_check(mesh)?;
    let mut joints = [Mat34::IDENTITY; MAX_JOINTS];
    mesh.pose(params.anim, &mut joints);
    let bounds: [Option<(Vec3, f32)>; MAX_JOINTS] =
        core::array::from_fn(|j| rsp_part_bounds(mesh, j));
    let mut parts = [RspPart {
        joint: 0,
        model: Mat34::IDENTITY,
        mv: Mat34::IDENTITY,
        draw: RspDraw {
            light: Vec3::ZERO,
            ambient: 1.0,
            cull_back: true,
        },
    }; MAX_JOINTS];
    let n = rsp_rigid_draws(ctx, mesh, model, params, &joints, &bounds, &mut parts)?;
    let mut tris = 0u32;
    for p in &parts[..n] {
        rsp_part_split(mesh, p.joint, &mut |_, t| tris += t.len() as u32);
    }
    Ok((n as u32, tris))
}

impl TnlContext {
    /// View matrix, focal length (pixels) and screen size: what a hardware
    /// T&L path needs to build its own projection.
    pub fn projection(&self) -> (Mat34, f32, Vec2) {
        (self.view, self.focal, self.screen)
    }
}

/// Whether a draw gets [`DEPTH_SPLIT`] bisection. Every target z-buffers
/// with per-vertex depth `1 - NEAR/z`, which is affine in screen space, so
/// an unsplit opaque triangle gets the same per-pixel depth: splitting it
/// buys nothing but triangles (castle64's lava sea: 12 → 198). Splits stay
/// where the vertices carry something that is not affine on screen or
/// where draw order matters:
/// - fog (per-vertex, by view depth);
/// - textured draws (conservative: their alpha may blend);
/// - translucent draws (tint or vertex alpha < 255: PC blends, and the
///   painter order is the blending order).
#[inline]
pub fn split_policy(ctx: &TnlContext, mesh: &Mesh, params: &ModelParams) -> bool {
    ctx.fog_on || mesh.has_uvs() || params.tint.a < 255 || !mesh.opaque
}

/// When fog is a draw's only reason to split ([`split_policy`]: opaque,
/// untextured), its range `(near, far)`: an edge with both ends nearer than
/// `near` (or both past `far`) has the same fog factor all along, so
/// bisecting it changes nothing and it isn't split. Big fogged floors near
/// the camera split far less (the showcase's carved terrain: 864 splits
/// to 0 there).
#[inline]
pub fn fog_split_band(ctx: &TnlContext, mesh: &Mesh, params: &ModelParams) -> Option<(f32, f32)> {
    (ctx.fog_on && !mesh.has_uvs() && params.tint.a == 255 && mesh.opaque)
        .then_some((ctx.light.fog.near, ctx.light.fog.far))
}

/// The depth span of edge `za`–`zb` for the split rule: zero when it lies
/// wholly on one side of the fog band (see [`fog_split_band`]).
#[inline(always)]
fn split_span(za: f32, zb: f32, band: Option<(f32, f32)>) -> f32 {
    if let Some((n, f)) = band
        && ((za <= n && zb <= n) || (za >= f && zb >= f))
    {
        return 0.0;
    }
    let d = za - zb;
    if d < 0.0 { -d } else { d }
}
/// Subdivision work stack; overflow emits the triangle unsplit (graceful).
const SPLIT_STACK: usize = 48;
/// Most depth bisections one draw makes (issue #68). The stack bounds the
/// pending work, not the depth: where the midpoint of an edge rounds back
/// onto an end (a vertex a damaged model put at 1e15), the left child is
/// its parent and the loop never ended — a frozen console. Past the budget
/// the rest of the draw is emitted unsplit. It compares the existing
/// `stats.splits` with a constant, so the hot loop gains no state;
/// content's busiest draw is far below it (the goldens and the work
/// baseline are unchanged).
pub(crate) const SPLIT_BUDGET: u32 = 16_384;

/// Deterministic work counters of [`tessellate`] — what the T&L actually did
/// for one draw (or, summed, for a frame). Identical on every target (same
/// code, same f32), so a host test can pin a scene's console workload
/// without an emulator: the profiling side of the "N64 is the ceiling"
/// rule. Backends sum them into [`crate::FrameStats`].
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TnlStats {
    /// Draws rejected whole by the bounding-sphere frustum test.
    pub culled: u32,
    /// Vertex transforms (+ lighting) computed — vertex-cache misses.
    pub verts: u32,
    /// Source triangles considered.
    pub tris_in: u32,
    /// Source triangles that needed near/guard-band clipping.
    pub clipped: u32,
    /// Bisections made by the depth-span rule ([`DEPTH_SPLIT`]).
    pub splits: u32,
    /// Triangles dropped as back faces (or degenerate): source triangles
    /// tested before any clipping/splitting, plus the rare split piece that
    /// rounds to zero area.
    pub backfaced: u32,
    /// Screen triangles handed to the backend.
    pub emitted: u32,
    /// Draws a backend sent whole to a hardware T&L path instead (the N64's
    /// RSP overlay, see [`rsp_eligible`]); their work is not in the fields
    /// above.
    pub rsp_draws: u32,
    /// Source triangles of those draws.
    pub rsp_tris: u32,
    /// Draws a backend's GPU transformed, lit and clipped itself (the 3DS's
    /// PICA200, see [`gpu_check`]); like `rsp_draws`, not in the fields
    /// above.
    pub gpu_draws: u32,
    /// Source triangles of those draws.
    pub gpu_tris: u32,
    /// Draws the PC native profile's GPU T&L path took ([`pc_gpu_check`],
    /// issue #51): like `rsp_draws` and `gpu_draws`, their work is not in
    /// the fields above (it was during Phase 1, when the path only
    /// decided). Zero on the consoles and the PC's console profiles.
    pub pc_gpu_draws: u32,
    /// Source triangles of those draws.
    pub pc_gpu_tris: u32,
    /// Draws that came through [`Renderer::draw_model_instances`]
    /// (one per instance), counted by backends that override it (the PC);
    /// the default loop leaves it zero.
    ///
    /// [`Renderer::draw_model_instances`]: crate::Renderer::draw_model_instances
    pub instanced: u32,
}

impl TnlStats {
    /// Field-wise sum (per-frame totals).
    pub fn add(&mut self, o: &TnlStats) {
        self.culled += o.culled;
        self.verts += o.verts;
        self.tris_in += o.tris_in;
        self.clipped += o.clipped;
        self.splits += o.splits;
        self.backfaced += o.backfaced;
        self.emitted += o.emitted;
        self.rsp_draws += o.rsp_draws;
        self.rsp_tris += o.rsp_tris;
        self.gpu_draws += o.gpu_draws;
        self.gpu_tris += o.gpu_tris;
        self.pc_gpu_draws += o.pc_gpu_draws;
        self.pc_gpu_tris += o.pc_gpu_tris;
        self.instanced += o.instanced;
    }
}

/// Linear blend of two already-lit vertex colors (gouraud interpolation for
/// clip-generated vertices).
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color::rgba(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b), mix(a.a, b.a))
}

/// A view-space vertex on its way to the screen: position, lit color, UV.
type ClipVert = (Vec3, Color, Vec2);

const NO_VERT: ClipVert = (Vec3::ZERO, Color::WHITE, Vec2::ZERO);

/// Clip a view-space polygon against `dist(v) >= 0` (Sutherland-Hodgman).
/// Returns the new vertex count.
fn clip_plane(
    verts: &[ClipVert; MAX_POLY],
    n_in: usize,
    out: &mut [ClipVert; MAX_POLY],
    dist: impl Fn(Vec3) -> f32,
) -> usize {
    let mut n_out = 0;
    for i in 0..n_in {
        let (a, ca, ua) = verts[i];
        let (b, cb, ub) = verts[(i + 1) % n_in];
        let (da, db) = (dist(a), dist(b));
        if da >= 0.0 {
            if n_out == MAX_POLY {
                return n_out;
            }
            out[n_out] = (a, ca, ua);
            n_out += 1;
        }
        if (da >= 0.0) != (db >= 0.0) {
            if n_out == MAX_POLY {
                return n_out;
            }
            // From the inside vertex toward the outside one, whichever comes
            // first in this polygon: the neighbor sharing the edge walks it
            // the other way and must get the same point bit for bit, or the
            // two leave a one-pixel crack between them (seen on the N64).
            out[n_out] = if da >= 0.0 {
                let t = da / (da - db);
                (a + (b - a) * t, lerp_color(ca, cb, t), ua + (ub - ua) * t)
            } else {
                let t = db / (db - da);
                (b + (a - b) * t, lerp_color(cb, ca, t), ub + (ua - ub) * t)
            };
            n_out += 1;
        }
    }
    n_out
}

/// Everything [`tessellate`] derives from the camera, the light and the
/// screen, computed once instead of per draw: the view matrix (two
/// normalizations), the focal length (the core's software `sin`/`cos`), the
/// guard-band extents, the normalized light direction and the light color
/// factors. Backends keep one and rebuild it on `set_camera` / `set_light`
/// (and on a screen-size change); [`tessellate_with`] takes it by reference.
/// The values are the same expressions [`tessellate`] used to evaluate per
/// draw, so the output is bit-identical.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TnlContext {
    camera: Camera3,
    light: Light,
    screen: Vec2,
    view: Mat34,
    focal: f32,
    center: Vec2,
    /// The near plane's view depth ([`Camera3::near_plane`]).
    near: f32,
    lim_x: f32,
    lim_y: f32,
    ldir: Vec3,
    /// Light / ambient colors as 0..1 factors. White yields exactly 1.0,
    /// keeping the default path bit-identical to the single-intensity model.
    lc: [f32; 3],
    ac: [f32; 3],
    /// Both light colors white: the single-intensity fast path applies.
    white: bool,
    fog_on: bool,
    /// [`Light::has_terms`]: lit draws take `render3d/lit.rs`.
    terms: bool,
    /// Local lights evaluated per vertex ([`TnlContext::with_local_lights`]),
    /// in view space. Last and small: every N64 draw's RSP test reads this
    /// context.
    n_locals: u8,
    view_locals: [ViewLight; MAX_VERTEX_LIGHTS],
    /// The water clock and ripples ([`TnlContext::with_water`]), read only
    /// by water draws.
    water: crate::water::WaterState,
}

impl TnlContext {
    pub fn new(camera: &Camera3, light: &Light, screen: Vec2) -> TnlContext {
        // fov -> focal length in pixels (vertical).
        let focal = focal_length(camera.fov_y, screen.y);
        let center = screen * 0.5;
        TnlContext {
            camera: *camera,
            light: *light,
            screen,
            view: camera.view(),
            focal,
            center,
            near: camera.near_plane(),
            // Guard-band frustum half-extents per unit of view depth.
            lim_x: center.x * GUARD / focal,
            lim_y: center.y * GUARD / focal,
            ldir: light.dir.normalized(),
            lc: [
                light.color.r as f32 / 255.0,
                light.color.g as f32 / 255.0,
                light.color.b as f32 / 255.0,
            ],
            ac: [
                light.ambient_color.r as f32 / 255.0,
                light.ambient_color.g as f32 / 255.0,
                light.ambient_color.b as f32 / 255.0,
            ],
            white: light.color == Color::WHITE && light.ambient_color == Color::WHITE,
            fog_on: light.fog.enabled(),
            terms: light.has_terms(),
            n_locals: 0,
            view_locals: [NO_LIGHT; MAX_VERTEX_LIGHTS],
            water: crate::water::WaterState::NONE,
        }
    }

    /// This context with the frame's water clock and ripples (the state a
    /// backend built from `Renderer::set_water` with its
    /// [`crate::Caps::max_ripples`]). Only water draws read it.
    pub fn with_water(mut self, water: &crate::water::WaterState) -> TnlContext {
        self.water = *water;
        self
    }

    /// This context seen from one eye of a stereo pair ([`crate::stereo`],
    /// issue #63): the eye `shift` world units right of the camera (left
    /// when negative), the picture's center moved so that a point
    /// `convergence` deep keeps its mono pixel (an off-axis frustum, no
    /// toe-in). Apply it before [`with_local_lights`](Self::with_local_lights),
    /// which works in view space. A zero shift returns the context as it is.
    #[inline(never)]
    pub fn with_eye(mut self, shift: f32, convergence: f32) -> TnlContext {
        if shift == 0.0 || convergence <= 0.0 {
            return self;
        }
        let v = &self.view.m;
        let right = Vec3::new(v[0][0], v[0][1], v[0][2]);
        self.view.m[0][3] -= shift;
        self.camera.eye += right * shift;
        self.camera.target += right * shift;
        self.center.x += shift * self.focal / convergence;
        self
    }

    /// This context with the global light's diffuse at `share` of itself,
    /// the ambient as it was: how the PC's CPU path lights a metal
    /// ([`crate::surface::diffuse`]).
    pub fn with_diffuse(mut self, share: f32) -> TnlContext {
        self.lc = self.lc.map(|c| c * share);
        self.white = false;
        self
    }

    /// This context with its fog, if it has any, fading to black: what is
    /// left of a light shining through it.
    pub fn with_black_fog(mut self) -> TnlContext {
        self.light.fog.color = Color::BLACK;
        self
    }

    /// This context without its fog: a draw that fades another way.
    pub fn without_fog(mut self) -> TnlContext {
        self.light.fog = Fog::NONE;
        self.fog_on = false;
        self
    }

    /// The water state of [`TnlContext::with_water`].
    pub fn water(&self) -> &crate::water::WaterState {
        &self.water
    }

    /// The camera this context projects with.
    pub fn camera(&self) -> &Camera3 {
        &self.camera
    }

    /// The light this context shades with.
    pub fn light(&self) -> &Light {
        &self.light
    }

    /// `p` (world) in view space: x right, y up, z the view depth.
    #[inline]
    pub fn view_point(&self, p: Vec3) -> Vec3 {
        self.view.transform_point(p)
    }

    /// The screen size this context projects to.
    pub fn screen(&self) -> Vec2 {
        self.screen
    }

    /// The focal length, pixels: a view-space point projects to
    /// `center + (x, -y) · focal / z`.
    pub fn focal(&self) -> f32 {
        self.focal
    }

    /// The screen center (the projection's origin).
    pub fn center(&self) -> Vec2 {
        self.center
    }

    /// The near plane's view depth: [`Camera3::near_plane`] of the camera
    /// this context was built from. Every clip, cull and z-buffer value
    /// ([`ScreenTri::z`] is `1 - near / depth`) reads it from here.
    pub fn near(&self) -> f32 {
        self.near
    }

    /// Where world point `p` lands on this context's picture, as the T&L
    /// projects a vertex there ([`Camera3::world_to_screen`] without
    /// rebuilding the constants; a stereo eye's shifted center included).
    /// `None` at or behind the near plane.
    pub fn world_to_screen(&self, p: Vec3) -> Option<Vec2> {
        project_point(&self.view, self.focal, self.center, self.near, p)
    }

    /// The guard band's half-extents per unit of view depth (x, y): the
    /// side planes every triangle is clipped to.
    pub fn guard(&self) -> (f32, f32) {
        (self.lim_x, self.lim_y)
    }

    /// `color` under the light's distance fog at view depth `zv` (alpha
    /// kept), as the T&L fogs an unlit vertex.
    pub fn fogged(&self, color: Color, zv: f32) -> Color {
        let fog = self.light.fog;
        if !fog.enabled() {
            return color;
        }
        let f = ((zv - fog.near) / (fog.far - fog.near)).clamp(0.0, 1.0);
        let mut c = lerp_color(color, fog.color, f);
        c.a = color.a;
        c
    }

    /// Whether a world sphere can touch the guard-band frustum (the T&L's
    /// whole-mesh cull, as a test).
    pub fn sphere_visible(&self, c: Vec3, r: f32) -> bool {
        let c = self.view.transform_point(c);
        let r2 = r * r;
        let outside = |d: f32, lim: f32| d < 0.0 && d * d > r2 * (lim * lim + 1.0);
        let near = self.near;
        let behind = c.z <= near && (near - c.z) * (near - c.z) >= r2;
        !(behind
            || outside(self.lim_x * c.z - c.x, self.lim_x)
            || outside(self.lim_x * c.z + c.x, self.lim_x)
            || outside(self.lim_y * c.z - c.y, self.lim_y)
            || outside(self.lim_y * c.z + c.y, self.lim_y))
    }
    /// Whether a world box can touch the guard-band frustum: false when all
    /// of its corners are past one plane of it.
    pub fn box_visible(&self, min: Vec3, max: Vec3) -> bool {
        // (Behind, left, right, below, above.)
        let mut past = 0b1_1111u8;
        for i in 0..8 {
            let c = self
                .view
                .transform_point(crate::foliage::corner(min, max, i));
            let planes = [
                c.z <= self.near,
                self.lim_x * c.z - c.x < 0.0,
                self.lim_x * c.z + c.x < 0.0,
                self.lim_y * c.z - c.y < 0.0,
                self.lim_y * c.z + c.y < 0.0,
            ];
            let of = planes
                .iter()
                .enumerate()
                .fold(0u8, |m, (k, &out)| m | (u8::from(out) << k));
            past &= of;
        }
        past == 0
    }

    /// This context with `lights` (the first [`MAX_VERTEX_LIGHTS`]) added to
    /// the vertex colors of every lit draw they reach — the per-vertex
    /// tier ([`crate::LightTier::PerVertex`]). Lights with no radius or no
    /// color are dropped. With no lights the T&L is exactly what it was
    /// without them.
    pub fn with_local_lights(mut self, lights: &[LocalLight]) -> TnlContext {
        let mut n = 0;
        for l in lights.iter() {
            if n == MAX_VERTEX_LIGHTS {
                break;
            }
            let k = l.intensity / 255.0;
            if l.radius <= 0.0 || k <= 0.0 || (l.color.r | l.color.g | l.color.b) == 0 {
                continue;
            }
            let spot = match l.kind {
                LightKind::Point => None,
                LightKind::Spot { dir, inner, outer } => {
                    let (co, inv) = crate::light::spot_cone(inner, outer);
                    Some((
                        self.view.transform_dir(dir.normalized()).normalized(),
                        co,
                        inv,
                    ))
                }
            };
            self.view_locals[n] = ViewLight {
                pos: self.view.transform_point(l.pos),
                color: [
                    l.color.r as f32 * k,
                    l.color.g as f32 * k,
                    l.color.b as f32 * k,
                ],
                radius: l.radius,
                inv_r2: 1.0 / (l.radius * l.radius),
                spot,
            };
            n += 1;
        }
        self.n_locals = n as u8;
        self
    }

    /// How many local lights this context evaluates per vertex (lights
    /// with no radius or color are dropped).
    pub fn local_light_count(&self) -> usize {
        self.n_locals as usize
    }

    /// Does any per-vertex local light reach a bounding sphere (view-space
    /// center `c`, squared radius `r2`)? Such a draw needs the CPU T&L on
    /// the N64 ([`RspReject::LocalLight`]).
    pub fn lights_touch(&self, c: Vec3, r2: f32) -> bool {
        self.view_locals[..self.n_locals as usize]
            .iter()
            .any(|l| reaches(l, c, r2))
    }

    /// Still valid for this camera, light and screen? Backends that can't
    /// hook every change (a resize) check this before reusing a context.
    pub fn matches(&self, camera: &Camera3, light: &Light, screen: Vec2) -> bool {
        self.camera == *camera && self.light == *light && self.screen == screen
    }
}
/// Does view-space light `l` reach the sphere (`c`, `r2`)? Sqrt-free:
/// `|p - c| < radius + r` squared, with `r` bounded by `r2`.
#[inline]
fn reaches(l: &ViewLight, c: Vec3, r2: f32) -> bool {
    let d = l.pos - c;
    let d2 = d.dot(d);
    let lr2 = l.radius * l.radius;
    // (R + r)² = R² + r² + 2Rr ≤ R² + r² + (R² + r²) — exact enough as a
    // conservative test, and exact for points (r = 0).
    if d2 >= 2.0 * (lr2 + r2) {
        return false;
    }
    let r = crate::math3d::sqrt(r2);
    d2 < (l.radius + r) * (l.radius + r)
}

/// Clip the triangle in `poly_a` against the near plane and the 4
/// guard-band side planes; the result is back in `poly_a` (`poly_b` is
/// scratch). Returns the vertex count. Out of line and cold: a few percent
/// of triangles need it, and inlined five times it was most of the T&L's
/// code size.
#[cold]
#[inline(never)]
fn clip_frustum(
    poly_a: &mut [ClipVert; MAX_POLY],
    poly_b: &mut [ClipVert; MAX_POLY],
    near: f32,
    lim_x: f32,
    lim_y: f32,
) -> usize {
    let mut n = clip_plane(poly_a, 3, poly_b, |v| v.z - near);
    n = clip_plane(poly_b, n, poly_a, |v| lim_x * v.z - v.x);
    n = clip_plane(poly_a, n, poly_b, |v| lim_x * v.z + v.x);
    n = clip_plane(poly_b, n, poly_a, |v| lim_y * v.z - v.y);
    n = clip_plane(poly_a, n, poly_b, |v| lim_y * v.z + v.y);
    *poly_a = *poly_b;
    n
}

/// Transform, light, clip, depth-subdivide, project and cull `mesh`,
/// handing each visible triangle to `emit`. Triangles are **not** sorted
/// here: backends batch the triangles of consecutive `draw_model` calls and
/// depth-sort the whole batch (see the module docs). The callback API exists
/// because clipping + subdivision have no static output bound — backends
/// push into a growable buffer.
///
/// `params` is the surface material: tint, emissive, [`Shading`],
/// double-sided and the animation pose for skinned meshes.
///
/// Returns what the draw cost in [`TnlStats`] (callers may ignore it).
/// Builds a [`TnlContext`] per call; backends drawing many meshes per frame
/// keep one and call [`tessellate_with`].
pub fn tessellate(
    mesh: &Mesh,
    model: &Mat34,
    camera: &Camera3,
    light: &Light,
    params: &ModelParams,
    screen: Vec2,
    emit: &mut dyn FnMut(ScreenTri),
) -> TnlStats {
    let ctx = TnlContext::new(camera, light, screen);
    let mut scratch = TnlScratch::new();
    tessellate_with(&ctx, &mut scratch, mesh, model, params, emit)
}

/// Working memory of one [`tessellate_with`] call — the vertex cache, the
/// clipping polygons, the depth-split stack and the skinned path's joint
/// matrices, ~9 KB — owned by the caller and reused across draws without
/// being cleared. Initializing it on every draw was most of a visible
/// draw's fixed cost on the N64: thousands of stores through an 8 KB
/// direct-mapped data cache before the first vertex. Every slot is written
/// before it is read (only the vertex-cache tags are reset per draw), so
/// reuse changes no output. Backends keep one (boxed: the N64 main stack is
/// 64 KB).
pub struct TnlScratch {
    tri: TriScratch,
    skin: [Mat34; POSE_JOINTS],
    world: [Mat34; POSE_JOINTS],
    viewm: [Mat34; POSE_JOINTS],
}

impl TnlScratch {
    pub const fn new() -> TnlScratch {
        TnlScratch {
            tri: TriScratch {
                cache_pos: [Vec3::ZERO; VCACHE],
                cache_col: [Color::WHITE; VCACHE],
                poly_a: [NO_VERT; MAX_POLY],
                poly_b: [NO_VERT; MAX_POLY],
                stack: [[NO_VERT; 3]; SPLIT_STACK],
            },
            skin: [Mat34::IDENTITY; POSE_JOINTS],
            world: [Mat34::IDENTITY; POSE_JOINTS],
            viewm: [Mat34::IDENTITY; POSE_JOINTS],
        }
    }
}

/// The per-triangle half of [`TnlScratch`] (vertex cache payload, clip
/// polygons, split stack).
struct TriScratch {
    cache_pos: [Vec3; VCACHE],
    cache_col: [Color; VCACHE],
    poly_a: [ClipVert; MAX_POLY],
    poly_b: [ClipVert; MAX_POLY],
    stack: [[ClipVert; 3]; SPLIT_STACK],
}

impl Default for TnlScratch {
    fn default() -> Self {
        Self::new()
    }
}

/// [`tessellate`] with the per-frame constants precomputed and the
/// caller's scratch memory.
pub fn tessellate_with(
    ctx: &TnlContext,
    scratch: &mut TnlScratch,
    mesh: &Mesh,
    model: &Mat34,
    params: &ModelParams,
    emit: &mut dyn FnMut(ScreenTri),
) -> TnlStats {
    // Water: displaced and shaded in the lit copy of the T&L (its own
    // vertex function), out of this path's way.
    if let Some(w) = &params.water {
        return lit::tessellate_water(ctx, scratch, mesh, model, params, w, emit);
    }
    // A local light may reach it, or the light has a two-color ambient or
    // a rim: the lit copy of the T&L (render3d/lit.rs), out of this path's
    // way.
    if (ctx.n_locals > 0 || ctx.terms)
        && params.shading != Shading::Unlit
        && let Some(stats) = lit::tessellate_lit(ctx, scratch, mesh, model, params, emit)
    {
        return stats;
    }
    let view = ctx.view;
    let mv = view.mul(model);
    let (lim_x, lim_y) = (ctx.lim_x, ctx.lim_y);

    // Whole-mesh frustum cull from the baked bounding sphere: a mesh that
    // cannot produce a single visible triangle costs one transform instead
    // of one per vertex. Output is unchanged (only invisible meshes skip).
    if let Some((c, r)) = mesh.bounds() {
        // sqrt-free (the core's sqrt is software on consoles): compare
        // squared distances against the squared, scale-adjusted radius.
        let c = mv.transform_point(c);
        let s = model.axis_scales_sq();
        let r2 = r * r * s.x.max(s.y).max(s.z);
        // Plane `lim*z - v >= 0` (normal length sqrt(lim²+1)): outside when
        // the signed distance is below -r.
        let outside = |d: f32, lim: f32| d < 0.0 && d * d > r2 * (lim * lim + 1.0);
        // Entirely behind the near plane: c.z + r <= near.
        let near = ctx.near;
        let behind = c.z <= near && (near - c.z) * (near - c.z) >= r2;
        if behind
            || outside(lim_x * c.z - c.x, lim_x)
            || outside(lim_x * c.z + c.x, lim_x)
            || outside(lim_y * c.z - c.y, lim_y)
            || outside(lim_y * c.z + c.y, lim_y)
        {
            return TnlStats {
                culled: 1,
                ..TnlStats::default()
            };
        }
    }

    let setup = Setup {
        focal: ctx.focal,
        center: ctx.center,
        near: ctx.near,
        lim_x,
        lim_y,
        ldir: ctx.ldir,
        light: &ctx.light,
        params,
        lc: ctx.lc,
        ac: ctx.ac,
        white: ctx.white,
        has_emissive: params.emissive.r | params.emissive.g | params.emissive.b != 0,
        fog_on: ctx.fog_on,
        tint_k: [
            params.tint.r as f32 / 255.0,
            params.tint.g as f32 / 255.0,
            params.tint.b as f32 / 255.0,
            params.tint.a as f32 / 255.0,
        ],
        split: split_policy(ctx, mesh, params),
        fog_band: fog_split_band(ctx, mesh, params),
        local_ldir: if mesh.joint_count() == 0 && params.shading == Shading::Gouraud {
            model_space_light(mesh, model, ctx.ldir)
        } else {
            None
        },
        palette: match (params.palette, mesh.slots) {
            (Some(p), Some(slots)) => Some((slots, [Color::WHITE, p[0], p[1], p[2], p[3]])),
            _ => None,
        },
    };

    if mesh.joint_count() == 0 {
        // Static mesh: one "joint" (the model matrix) and no joint arrays —
        // the common case stays as cheap as before skeletons existed.
        tessellate_joints::<false, false, false>(
            mesh,
            &[*model],
            &[mv],
            &setup,
            &mut scratch.tri,
            emit,
        )
    } else {
        // Only the first `joints` matrices are written (pose included) and
        // read.
        let joints = mesh.pose(params.anim, &mut scratch.skin);
        for j in 0..joints {
            scratch.world[j] = model.mul(&scratch.skin[j]);
            scratch.viewm[j] = view.mul(&scratch.world[j]);
        }
        let (world, viewm) = (&scratch.world[..joints], &scratch.viewm[..joints]);
        let tri = &mut scratch.tri;
        if mesh.has_wide_skin() {
            tessellate_joints::<true, true, true>(mesh, world, viewm, &setup, tri, emit)
        } else if mesh.has_blend() {
            tessellate_joints::<true, true, false>(mesh, world, viewm, &setup, tri, emit)
        } else {
            tessellate_joints::<true, false, false>(mesh, world, viewm, &setup, tri, emit)
        }
    }
}

/// An unused `influences` (the paths without four weights never read it).
const NO_INFLUENCE: [(usize, f32); MAX_SKIN_WEIGHTS] = [(0, 0.0); MAX_SKIN_WEIGHTS];

/// Per-draw constants shared by the static and skinned paths.
struct Setup<'a> {
    focal: f32,
    center: Vec2,
    /// [`TnlContext::near`].
    near: f32,
    lim_x: f32,
    lim_y: f32,
    ldir: Vec3,
    light: &'a Light,
    params: &'a ModelParams,
    /// Light / ambient colors as 0..1 factors. White yields exactly 1.0,
    /// keeping the default path bit-identical to the single-intensity model.
    lc: [f32; 3],
    ac: [f32; 3],
    /// Both light colors white: the single-intensity fast path applies.
    white: bool,
    has_emissive: bool,
    fog_on: bool,
    /// `params.tint` as 0..1 factors: the same quotients `finish` took per
    /// vertex (4 divisions), once per draw.
    tint_k: [f32; 4],
    /// Apply the [`DEPTH_SPLIT`] rule (see [`split_policy`]).
    split: bool,
    /// Fog as the only reason to split: its range ([`fog_split_band`]).
    fog_band: Option<(f32, f32)>,
    /// The light direction in model space, when the static path may light
    /// model-space normals directly ([`model_space_light`]).
    local_ldir: Option<Vec3>,
    /// The mesh's slots and the draw's palette, indexed by slot (entry 0
    /// white: slot 0 multiplies by 255, which keeps the color exactly).
    /// `None` unless the draw has a palette and the mesh has slots: the
    /// default path reads `mesh.color` as before.
    palette: Option<(&'a [u8], [Color; 5])>,
}

/// `a * b / 255` per RGB channel, rounded (`(a*b + 127) / 255`, exact for
/// b = 255); alpha stays `c`'s. The palette multiply ([`crate::Palette`]).
#[inline(always)]
fn palette_mul(c: Color, p: Color) -> Color {
    let mul = |a: u8, b: u8| ((a as u32 * b as u32 + 127) / 255) as u8;
    Color::rgba(mul(c.r, p.r), mul(c.g, p.g), mul(c.b, p.b), c.a)
}

impl Setup<'_> {
    /// Vertex `i`'s color before tint and lighting: the baked color, times
    /// its palette entry when the draw recolors slots. One predictable
    /// branch per vertex when unused.
    #[inline(always)]
    fn base_color(&self, mesh: &Mesh, i: usize) -> Color {
        let c = mesh.color(i);
        match &self.palette {
            None => c,
            Some((slots, pal)) => palette_mul(c, pal[(slots[i] as usize).min(MAX_SLOT as usize)]),
        }
    }

    /// Final vertex color from a world-space normal and the view depth.
    #[inline(always)]
    fn shade(&self, c: Color, n: Vec3, z: f32) -> Color {
        self.shade_with(c, || -n.dot(self.ldir), z)
    }

    /// [`Setup::shade`] with the raw diffuse term (`-n · l`) supplied by
    /// the caller (the model-space lighting path), evaluated only when the
    /// shading mode is lit.
    #[inline(always)]
    fn shade_with(&self, c: Color, diffuse: impl FnOnce() -> f32, z: f32) -> Color {
        let light = self.light;
        let k = match self.params.shading {
            Shading::Unlit => [1.0, 1.0, 1.0],
            Shading::Gouraud | Shading::Flat => {
                let diffuse = diffuse();
                let diffuse = if diffuse > 0.0 { diffuse } else { 0.0 };
                let d = (1.0 - light.ambient) * diffuse;
                if self.white {
                    // White light: one intensity (identical result, less work).
                    let i = light.ambient + d;
                    return self.finish(c, [i, i, i], z);
                }
                [
                    light.ambient * self.ac[0] + d * self.lc[0],
                    light.ambient * self.ac[1] + d * self.lc[1],
                    light.ambient * self.ac[2] + d * self.lc[2],
                ]
            }
        };
        self.finish(c, k, z)
    }

    /// Tint × light, then emissive and fog.
    #[inline(always)]
    fn finish(&self, c: Color, k: [f32; 3], z: f32) -> Color {
        self.fog(self.finish_unfogged(c, k), z)
    }

    /// The fog of [`Setup::finish`] (alpha kept).
    #[inline(always)]
    fn fog(&self, mut out: Color, z: f32) -> Color {
        let fog = self.light.fog;
        if self.fog_on {
            let f = ((z - fog.near) / (fog.far - fog.near)).clamp(0.0, 1.0);
            let a = out.a;
            out = lerp_color(out, fog.color, f);
            out.a = a;
        }
        out
    }

    /// Tint × light, then emissive: [`Setup::finish`] before the fog.
    #[inline(always)]
    fn finish_unfogged(&self, c: Color, k: [f32; 3]) -> Color {
        let t = self.tint_k;
        // v * (tint / 255) * k, with the quotient from `Setup`: the same
        // operations in the same order as dividing here, so bit-identical.
        let mul = |v: u8, t: f32, k: f32| (v as f32 * t * k) as u8;
        let mut out = Color::rgba(
            mul(c.r, t[0], k[0]),
            mul(c.g, t[1], k[1]),
            mul(c.b, t[2], k[2]),
            (c.a as f32 * t[3]) as u8,
        );
        let e = self.params.emissive;
        if self.has_emissive {
            out.r = out.r.saturating_add(e.r);
            out.g = out.g.saturating_add(e.g);
            out.b = out.b.saturating_add(e.b);
        }
        out
    }
}

/// Direct-mapped per-draw vertex cache: a vertex shared by several
/// triangles is transformed (and, unless flat-shaded, lit) once. Fixed size,
/// on the stack — no allocator on consoles. Results are bit-identical to
/// recomputing (same inputs, same operations).
const VCACHE: usize = 32;

/// `SKINNED` / `SMOOTH` / `WIDE` are const parameters so the static and
/// rigid paths compile without any per-vertex joint or blend lookup; `WIDE`
/// (four weights, `SKW4`) is only ever true on the PC and the Web, and a
/// console build never instantiates it. Out of line: each
/// path is its own function, so the static one (most draws) stays compact
/// in the N64's 16 KB instruction cache instead of being one 60 KB body
/// with the skinned paths.
#[inline(never)]
fn tessellate_joints<const SKINNED: bool, const SMOOTH: bool, const WIDE: bool>(
    mesh: &Mesh,
    world: &[Mat34],
    viewm: &[Mat34],
    s: &Setup,
    scratch: &mut TriScratch,
    emit: &mut dyn FnMut(ScreenTri),
) -> TnlStats {
    let TriScratch {
        cache_pos,
        cache_col,
        poly_a,
        poly_b,
        stack,
    } = scratch;
    let mut stats = TnlStats::default();
    let mut verts = 0u32;
    let joint = |i: usize| if SKINNED { mesh.joint_of(i) } else { 0 };
    let flat = s.params.shading == Shading::Flat;
    let (lim_x, lim_y, focal, center) = (s.lim_x, s.lim_y, s.focal, s.center);
    let near = s.near;
    // Only the tags start empty: the payload (`cache_pos` / `cache_col`,
    // in the caller's scratch) is written on every miss.
    let mut tag = [u32::MAX; VCACHE];
    let textured = mesh.has_uvs();
    // (view-space position, shaded color — unused when flat).
    let mut vertex = |i: usize| -> (Vec3, Color) {
        let slot = i % VCACHE;
        if tag[slot] == i as u32 {
            return (cache_pos[slot], cache_col[slot]);
        }
        verts += 1;
        let j = joint(i);
        let local = mesh.position(i);
        // Four weights: the sum over the vertex's joints; else the rigid
        // joint, blended toward a second one when `SKW2` says so.
        let inf = if WIDE {
            mesh.influences(i)
        } else {
            NO_INFLUENCE
        };
        let mut p;
        let blend = if SMOOTH && !WIDE {
            mesh.blend_of(i)
        } else {
            None
        };
        if WIDE {
            p = skin_wide_point(viewm, viewm.len(), &inf, local);
        } else {
            p = viewm[j].transform_point(local);
            if let Some((j2, w)) = blend {
                let p2 = viewm[j2].transform_point(local);
                p = p + (p2 - p) * w;
            }
        }
        let col = match s.params.shading {
            Shading::Flat => Color::WHITE,
            Shading::Unlit => s.shade(s.base_color(mesh, i), Vec3::ZERO, p.z),
            Shading::Gouraud if !SKINNED && s.local_ldir.is_some() => {
                // Rotation + uniform scale: light the model-space normal
                // with the light turned into model space (Setup).
                let ll = s.local_ldir.unwrap_or(Vec3::ZERO);
                let nl = mesh.normal(i);
                s.shade_with(s.base_color(mesh, i), || -nl.dot(ll), p.z)
            }
            Shading::Gouraud => {
                let nl = mesh.normal(i);
                let n = if WIDE {
                    skin_wide_dir(world, world.len(), &inf, nl)
                } else {
                    let mut n = world[j].transform_dir(nl);
                    if let Some((j2, w)) = blend {
                        n = n + (world[j2].transform_dir(nl) - n) * w;
                    }
                    n
                };
                s.shade(s.base_color(mesh, i), n.normalized(), p.z)
            }
        };
        tag[slot] = i as u32;
        cache_pos[slot] = p;
        cache_col[slot] = col;
        (p, col)
    };

    // `poly_a` / `poly_b` / `stack` come from the caller's scratch and are
    // never cleared: initializing them per triangle (3.8 KB of stores, most
    // of the VR4300's 8 KB data cache) was once the N64's single largest
    // T&L cost, and per draw still most of a draw's fixed cost. Every slot
    // is written before it is read, so reuse changes no output.
    // Whole triangles of the index buffer: iterating them needs no bounds
    // checks at all.
    let tris = mesh.indices.as_flattened().as_chunks::<6>().0;
    stats.tris_in = tris.len() as u32;
    for t in tris {
        let idx = [
            u16::from_le_bytes([t[0], t[1]]) as usize,
            u16::from_le_bytes([t[2], t[3]]) as usize,
            u16::from_le_bytes([t[4], t[5]]) as usize,
        ];
        let v = [vertex(idx[0]), vertex(idx[1]), vertex(idx[2])];
        let vs = [v[0].0, v[1].0, v[2].0];
        // Entirely behind the near plane: gone.
        if vs[0].z <= near && vs[1].z <= near && vs[2].z <= near {
            continue;
        }
        // Back faces go before any clipping, depth splitting or flat
        // lighting. With the eye at the view-space origin, the projected
        // (Y-down) area of a triangle is -f² · p0·((p1-p0)×(p2-p0)) / (z0 z1
        // z2), and every clipped or split piece lies in the same plane, so
        // this sign is the one the per-piece screen test below finds — it
        // just used to find it after clipping and bisecting pieces that were
        // all thrown away (castle64's throne: 592 culled pieces from 276
        // source triangles).
        if !s.params.double_sided && (vs[1] - vs[0]).cross(vs[2] - vs[0]).dot(vs[0]) >= 0.0 {
            stats.backfaced += 1;
            continue;
        }
        let colors = if flat {
            // One light value per triangle, from the world-space face normal.
            let p: [Vec3; 3] = core::array::from_fn(|k| {
                let i = idx[k];
                let local = mesh.position(i);
                if WIDE {
                    return skin_wide_point(world, world.len(), &mesh.influences(i), local);
                }
                let a = world[joint(i)].transform_point(local);
                match if SMOOTH { mesh.blend_of(i) } else { None } {
                    Some((j2, w)) => a + (world[j2].transform_point(local) - a) * w,
                    None => a,
                }
            });
            let n = (p[1] - p[0]).cross(p[2] - p[0]).normalized();
            [
                s.shade(s.base_color(mesh, idx[0]), n, vs[0].z),
                s.shade(s.base_color(mesh, idx[1]), n, vs[1].z),
                s.shade(s.base_color(mesh, idx[2]), n, vs[2].z),
            ]
        } else {
            [v[0].1, v[1].1, v[2].1]
        };

        let inside = |v: Vec3| {
            v.z > near
                && v.x >= -lim_x * v.z
                && v.x <= lim_x * v.z
                && v.y >= -lim_y * v.z
                && v.y <= lim_y * v.z
        };
        for k in 0..3 {
            let uv = if textured {
                mesh.uv(idx[k])
            } else {
                Vec2::ZERO
            };
            poly_a[k] = (vs[k], colors[k], uv);
        }
        let mut n_poly = 3;
        if !(inside(vs[0]) && inside(vs[1]) && inside(vs[2])) {
            stats.clipped += 1;
            n_poly = clip_frustum(poly_a, poly_b, near, lim_x, lim_y);
            if n_poly < 3 {
                continue;
            }
        }

        // One division per vertex: `inv` = 1 / view depth serves the
        // projection and the z-buffer depth (`1 - NEAR / z`).
        let project = |v: Vec3, inv: f32| {
            let k = focal * inv;
            Vec2::new(
                center.x + v.x * k,
                center.y - v.y * k, // world Y-up -> screen Y-down
            )
        };
        // Fan-triangulate the clipped polygon, then depth-subdivide each
        // fan triangle (DFS with a fixed stack): any edge spanning more
        // than DEPTH_SPLIT of view depth is bisected, recursively, so every
        // emitted triangle is depth-uniform enough for painter sorting.
        for k in 1..n_poly - 1 {
            stack[0] = [poly_a[0], poly_a[k], poly_a[k + 1]];
            let mut top = 1usize;
            while top > 0 {
                top -= 1;
                let tri = stack[top];
                // Worst depth-spanning edge (cyclic: 0-1, 1-2, 2-0).
                let span = |a: usize, b: usize| split_span(tri[a].0.z, tri[b].0.z, s.fog_band);
                let worst = if !s.split {
                    (0.0, 0)
                } else {
                    let (s01, s12, s20) = (span(0, 1), span(1, 2), span(2, 0));
                    if s01 >= s12 && s01 >= s20 {
                        (s01, 0)
                    } else if s12 >= s20 {
                        (s12, 1)
                    } else {
                        (s20, 2)
                    }
                };
                if worst.0 > DEPTH_SPLIT && top + 2 <= SPLIT_STACK && stats.splits < SPLIT_BUDGET {
                    // Rotate so the split edge is (a, b); bisect keeping the
                    // CCW winding: (a, m, c) + (m, b, c).
                    let (a, b, c) = match worst.1 {
                        0 => (tri[0], tri[1], tri[2]),
                        1 => (tri[1], tri[2], tri[0]),
                        _ => (tri[2], tri[0], tri[1]),
                    };
                    let mid = (
                        (a.0 + b.0) * 0.5,
                        lerp_color(a.1, b.1, 0.5),
                        (a.2 + b.2) * 0.5,
                    );
                    stack[top] = [a, mid, c];
                    stack[top + 1] = [mid, b, c];
                    top += 2;
                    stats.splits += 1;
                    continue;
                }
                let [
                    (mut v0, mut c0, mut u0),
                    (mut v1, mut c1, mut u1),
                    (v2, c2, u2),
                ] = tri;
                let mut inv = [1.0 / v0.z, 1.0 / v1.z, 1.0 / v2.z];
                let mut pts = [
                    project(v0, inv[0]),
                    project(v1, inv[1]),
                    project(v2, inv[2]),
                ];
                // Backface cull: front faces are CCW in world space, which
                // lands as positive signed area in Y-down screen space.
                let area = (pts[1].x - pts[0].x) * (pts[2].y - pts[0].y)
                    - (pts[2].x - pts[0].x) * (pts[1].y - pts[0].y);
                if area <= 0.0 {
                    if !s.params.double_sided || area == 0.0 {
                        stats.backfaced += 1;
                        continue;
                    }
                    // Double-sided: emit the back face with flipped winding.
                    core::mem::swap(&mut v0, &mut v1);
                    core::mem::swap(&mut c0, &mut c1);
                    core::mem::swap(&mut u0, &mut u1);
                    pts.swap(0, 1);
                    inv.swap(0, 1);
                }
                let depth = v0.z.max(v1.z).max(v2.z);
                let zn = |inv: f32| 1.0 - near * inv;
                stats.emitted += 1;
                emit(ScreenTri {
                    pts,
                    colors: [c0, c1, c2],
                    depth,
                    z: [zn(inv[0]), zn(inv[1]), zn(inv[2])],
                    uv: [u0, u1, u2],
                    w: [v0.z, v1.z, v2.z],
                });
            }
        }
    }
    stats.verts = verts;
    stats
}

/// What a texture does past its edges in a batch (backend helper).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum TexWrap {
    /// Tiles: a model's draw.
    #[default]
    Repeat,
    /// Stops at the edge texel ([`crate::DrawFlags::CLAMP`]).
    Clamp,
    /// A billboard: stops at the edge, and a texel less than half opaque is
    /// not drawn where the target cuts sprites out.
    Cutout,
}

/// What a backend's batch triangles sample (backend helper): the sprite,
/// tiled or clamped ([`TexWrap`]), its filter already resolved
/// (never [`TexFilter::Default`]) and the detail layer of the draw.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TexBind {
    pub id: u32,
    pub wrap: TexWrap,
    pub filter: TexFilter,
    pub detail: Option<DetailTexture>,
    /// A water draw's detail-layer scroll, in 1/65536 of its repeat (u, v)
    /// ([`crate::Water::detail_offset`]): consoles scroll the second tile
    /// by it. `None` for every other draw (and on the PC, which reads the
    /// scroll from its water sets).
    pub water: Option<[u16; 2]>,
}

impl TexBind {
    /// A model draw's binding: `default` replaces [`TexFilter::Default`].
    pub fn model(id: u32, params: &ModelParams, default: TexFilter) -> TexBind {
        TexBind {
            id,
            wrap: if params.flags.clamp() && params.water.is_none() {
                TexWrap::Clamp
            } else {
                TexWrap::Repeat
            },
            filter: match params.filter {
                TexFilter::Default => default,
                f => f,
            },
            detail: params.detail,
            water: None,
        }
    }

    /// A billboard's binding (clamped, the target's filter, no detail).
    pub fn billboard(id: u32, default: TexFilter) -> TexBind {
        TexBind {
            id,
            wrap: TexWrap::Cutout,
            filter: default,
            detail: None,
            water: None,
        }
    }

    /// This binding for a water draw at `time`: its detail layer's scroll
    /// ([`crate::Water::detail_offset`]) in 1/65536 of a repeat.
    pub fn with_water(self, water: &crate::Water, time: f32) -> TexBind {
        let scale = self.detail.map_or(1.0, |d| d.scale());
        let o = water.detail_offset(time, scale);
        let q = |v: f32| (crate::math3d::to_i32(v * 65536.0) & 0xFFFF) as u16;
        TexBind {
            water: Some([q(o.x), q(o.y)]),
            ..self
        }
    }

    /// A non-zero sort key: equal bindings share it, so a batch sorted by
    /// it binds each texture state once (unequal bindings may collide; the
    /// backends compare bindings, not keys, before rebinding).
    pub fn group(&self) -> u64 {
        let d = self.detail.map_or(0, |d| {
            (d.sprite.0 as u64 & 0x00FF_FFFF) << 4 | d.scale_log2 as u64
        });
        ((self.id as u64) << 32 | d << 4 | (self.filter as u64) << 2 | self.wrap as u64) + 1
    }
}

/// Normalized `[u0, v0, u1, v1]` of a sprite region (pixels) inside a
/// `tex_w` x `tex_h` texture; the whole texture for `None`.
pub fn region_uv(region: Option<crate::math::Rect>, tex_w: f32, tex_h: f32) -> [f32; 4] {
    match region {
        Some(r) if tex_w > 0.0 && tex_h > 0.0 => [
            r.pos.x / tex_w,
            r.pos.y / tex_h,
            (r.pos.x + r.size.x) / tex_w,
            (r.pos.y + r.size.y) / tex_h,
        ],
        _ => [0.0, 0.0, 1.0, 1.0],
    }
}

/// Camera-facing quad ("billboard") as two screen triangles: a sprite in 3D
/// space — coins, smoke, sparks, distant trees. `params.size` is in world
/// units, `params.rotation` rolls the quad in screen space (radians), `uv`
/// is the sprite sub-rectangle `[u0, v0, u1, v1]` (normalized; flipbook
/// frames — backends derive it from `params.region`). Colors are the tint
/// with the light's distance fog (billboards are unlit). Returns `None`
/// when the quad is behind the near plane or entirely off screen.
pub fn billboard(
    camera: &Camera3,
    light: &Light,
    screen: Vec2,
    pos: Vec3,
    params: &crate::render::BillboardParams,
    uv: [f32; 4],
) -> Option<[ScreenTri; 2]> {
    billboard_with(&TnlContext::new(camera, light, screen), pos, params, uv)
}

/// [`billboard`] with the per-frame constants precomputed (the view matrix
/// and focal length cost two normalizations and a software sin/cos per
/// call otherwise). Same expressions, so the same triangles.
pub fn billboard_with(
    ctx: &TnlContext,
    pos: Vec3,
    params: &crate::render::BillboardParams,
    uv: [f32; 4],
) -> Option<[ScreenTri; 2]> {
    let (size, rotation, tint) = (params.size, params.rotation, params.tint);
    let (light, screen) = (&ctx.light, ctx.screen);
    let c = ctx.view.transform_point(pos);
    // The quad's corners share the center's depth (screen-aligned): in
    // front of the near plane it needs no clipping. (It once required
    // twice NEAR, which in a world drawn at 1/128 scale hid every
    // billboard within 12.8 m of the camera.)
    let near = ctx.near;
    if c.z <= near {
        return None;
    }
    let (focal, center) = (ctx.focal, ctx.center);
    let (sn, cs) = if rotation.to_bits() == 0 {
        // sin/cos of +0.0 are exactly 0 and 1 (see math3d's tests).
        (0.0, 1.0)
    } else {
        (crate::math3d::sin(rotation), crate::math3d::cos(rotation))
    };
    let (hw, hh) = (size.x * 0.5, size.y * 0.5);
    // Corners in view space (x right, y up): TL, TR, BR, BL.
    let corner = |x: f32, y: f32| {
        let (rx, ry) = (x * cs - y * sn, x * sn + y * cs);
        Vec2::new(
            center.x + (c.x + rx) * focal / c.z,
            center.y - (c.y + ry) * focal / c.z,
        )
    };
    let pts = [
        corner(-hw, hh),
        corner(hw, hh),
        corner(hw, -hh),
        corner(-hw, -hh),
    ];
    let (min_x, max_x) = pts
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.x), b.max(p.x)));
    let (min_y, max_y) = pts
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.y), b.max(p.y)));
    if max_x < 0.0 || max_y < 0.0 || min_x > screen.x || min_y > screen.y {
        return None;
    }
    // Bounded coordinates (RDP fixed point): very close, huge quads skip.
    let limit = screen.x.max(screen.y) * 4.0;
    if min_x < -limit || min_y < -limit || max_x > limit || max_y > limit {
        return None;
    }
    let mut color = tint;
    let fog = light.fog;
    if fog.enabled() {
        let f = ((c.z - fog.near) / (fog.far - fog.near)).clamp(0.0, 1.0);
        color = lerp_color(tint, fog.color, f);
        color.a = tint.a;
    }
    let z = 1.0 - near / c.z;
    let uvs = [
        Vec2::new(uv[0], uv[1]),
        Vec2::new(uv[2], uv[1]),
        Vec2::new(uv[2], uv[3]),
        Vec2::new(uv[0], uv[3]),
    ];
    let tri = |a: usize, b: usize, d: usize| ScreenTri {
        pts: [pts[a], pts[b], pts[d]],
        colors: [color; 3],
        depth: c.z,
        z: [z; 3],
        uv: [uvs[a], uvs[b], uvs[d]],
        w: [c.z; 3],
    };
    Some([tri(0, 1, 2), tri(0, 2, 3)])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn painter_keys_sort_far_first_then_by_submission() {
        let depths = [2.0f32, 9.5, 0.06, 9.5, 300.0];
        let mut keys: std::vec::Vec<u64> = depths
            .iter()
            .enumerate()
            .map(|(i, d)| painter_key(*d, i))
            .collect();
        keys.sort_unstable();
        let order: std::vec::Vec<usize> = keys.into_iter().map(painter_index).collect();
        // 300 first; the two 9.5s keep submission order; nearest last.
        assert_eq!(order, [4, 1, 3, 0, 2]);
    }

    #[test]
    fn billboards_face_the_camera_and_cull() {
        let cam = Camera3::default(); // at z = -5 looking at the origin
        let screen = Vec2::new(320.0, 240.0);
        let [a, b] = billboard(
            &cam,
            &DEFAULT_LIGHT,
            screen,
            Vec3::ZERO,
            &crate::render::BillboardParams::DEFAULT,
            [0.0, 0.0, 1.0, 1.0],
        )
        .unwrap();
        // Centered on screen, front-facing (positive area), one depth.
        let area = |t: &ScreenTri| {
            let p = t.pts;
            (p[1].x - p[0].x) * (p[2].y - p[0].y) - (p[2].x - p[0].x) * (p[1].y - p[0].y)
        };
        assert!(area(&a) > 0.0 && area(&b) > 0.0);
        let cx = (a.pts[0].x + a.pts[1].x) * 0.5;
        assert!((cx - 160.0).abs() < 1e-3);
        assert_eq!(a.uv[0], Vec2::new(0.0, 0.0), "top-left corner samples v0");
        assert!(a.pts[0].y < a.pts[2].y, "v0 is the top of the screen quad");
        assert!((a.w[0] - 5.0).abs() < 1e-4 && a.z[0] == a.z[2]);
        // Behind the camera / off screen: nothing.
        let behind = billboard(
            &cam,
            &DEFAULT_LIGHT,
            screen,
            Vec3::new(0.0, 0.0, -10.0),
            &crate::render::BillboardParams::DEFAULT,
            [0.0, 0.0, 1.0, 1.0],
        );
        assert!(behind.is_none());
        let aside = billboard(
            &cam,
            &DEFAULT_LIGHT,
            screen,
            Vec3::new(50.0, 0.0, 0.0),
            &crate::render::BillboardParams::DEFAULT,
            [0.0, 0.0, 1.0, 1.0],
        );
        assert!(aside.is_none());
    }

    /// Unit cube TMDL built in memory (24 verts, 36 indices, per-face
    /// normals/colors) — mirrors what the asset pipeline bakes.
    pub fn cube_tmdl() -> std::vec::Vec<u8> {
        // (normal, color) per face; 4 verts per face.
        let faces: [(Vec3, [u8; 4]); 6] = [
            (Vec3::new(0.0, 0.0, -1.0), [230, 80, 80, 255]),
            (Vec3::new(0.0, 0.0, 1.0), [80, 230, 80, 255]),
            (Vec3::new(-1.0, 0.0, 0.0), [80, 80, 230, 255]),
            (Vec3::new(1.0, 0.0, 0.0), [230, 230, 80, 255]),
            (Vec3::new(0.0, -1.0, 0.0), [230, 80, 230, 255]),
            (Vec3::new(0.0, 1.0, 0.0), [80, 230, 230, 255]),
        ];
        let mut positions: std::vec::Vec<f32> = std::vec::Vec::new();
        let mut normals: std::vec::Vec<f32> = std::vec::Vec::new();
        let mut colors: std::vec::Vec<u8> = std::vec::Vec::new();
        let mut indices: std::vec::Vec<u16> = std::vec::Vec::new();
        for (f, (n, c)) in faces.iter().enumerate() {
            // Build the face quad from the normal's basis.
            let u = if n.y.abs() > 0.9 {
                Vec3::new(1.0, 0.0, 0.0)
            } else {
                Vec3::new(0.0, 1.0, 0.0).cross(*n).normalized()
            };
            let v = n.cross(u);
            let base = (f * 4) as u16;
            for (su, sv) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
                let p = *n * 0.5 + u * su + v * sv;
                positions.extend_from_slice(&[p.x, p.y, p.z]);
                normals.extend_from_slice(&[n.x, n.y, n.z]);
                colors.extend_from_slice(c);
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        let mut blob = std::vec::Vec::new();
        blob.extend_from_slice(TMDL_MAGIC);
        blob.extend_from_slice(&(positions.len() as u32 / 3).to_le_bytes());
        blob.extend_from_slice(&(indices.len() as u32).to_le_bytes());
        for p in &positions {
            blob.extend_from_slice(&p.to_le_bytes());
        }
        for n in &normals {
            blob.extend_from_slice(&n.to_le_bytes());
        }
        blob.extend_from_slice(&colors);
        for i in &indices {
            blob.extend_from_slice(&i.to_le_bytes());
        }
        blob
    }

    #[test]
    fn tmdl_roundtrip() {
        let blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert_eq!(mesh.vertex_count, 24);
        assert_eq!(mesh.index_count, 36);
        assert_eq!(mesh.color(0), Color::rgba(230, 80, 80, 255));
        assert!((mesh.normal(4).z - 1.0).abs() < 1e-6);
    }

    #[test]
    fn split_policy_splits_only_fogged_textured_or_translucent_draws() {
        let (cube, tex) = (cube_tmdl(), textured_cube());
        let (cube, tex) = (
            Mesh::from_tmdl(&cube).unwrap(),
            Mesh::from_tmdl(&tex).unwrap(),
        );
        let screen = Vec2::new(320.0, 240.0);
        let plain = TnlContext::new(&Camera3::default(), &DEFAULT_LIGHT, screen);
        let fogged = TnlContext::new(
            &Camera3::default(),
            &Light {
                fog: Fog {
                    color: Color::BLACK,
                    near: 1.0,
                    far: 9.0,
                },
                ..DEFAULT_LIGHT
            },
            screen,
        );
        let opaque = ModelParams::DEFAULT;
        let glass = ModelParams::tinted(Color::rgba(255, 255, 255, 100));
        assert!(!split_policy(&plain, &cube, &opaque));
        assert!(split_policy(&fogged, &cube, &opaque));
        assert!(split_policy(&plain, &cube, &glass));
        assert!(split_policy(&plain, &tex, &opaque));
        // Vertex alpha counts too.
        let mut blob = cube_tmdl();
        let colors_at = 12 + 24 * 12 * 2;
        blob[colors_at + 3] = 10;
        assert!(split_policy(
            &plain,
            &Mesh::from_tmdl(&blob).unwrap(),
            &opaque
        ));
    }

    #[test]
    fn model_space_light_matches_world_space_lighting() {
        let blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let rot = Vec3::new(0.3, 0.9, -0.2);
        let at = Vec3::new(0.2, -0.1, 3.0);
        let uniform = Mat34::from_rotation_scale_translation(rot, Vec3::new(1.5, 1.5, 1.5), at);
        let l = DEFAULT_LIGHT.dir.normalized();
        assert!(model_space_light(&mesh, &uniform, l).is_some());
        // Non-uniform scale: fine for a box (axis-aligned normals, like
        // castle64's blocks), not for free normals (the world path then).
        let stretched = Mat34::from_rotation_scale_translation(rot, Vec3::new(1.5, 1.5, 1.6), at);
        assert!(model_space_light(&mesh, &stretched, l).is_some());
        let free = Mesh {
            axis_normals: false,
            ..mesh
        };
        assert!(model_space_light(&free, &stretched, l).is_none());
        // The same cube with normals 1% long is lit in world space (they
        // are renormalized there): the colors must agree within rounding.
        let mut long = blob.clone();
        let normals_at = 12 + 24 * 12;
        for k in 0..24 * 3 {
            let at = normals_at + k * 4;
            let v = f32::from_le_bytes(long[at..at + 4].try_into().unwrap()) * 1.01;
            long[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        let world = Mesh::from_tmdl(&long).unwrap();
        assert!(model_space_light(&world, &uniform, l).is_none());
        for model in [uniform, stretched] {
            let a = collect(&mesh, &model, &Camera3::default(), Color::WHITE);
            let b = collect(&world, &model, &Camera3::default(), Color::WHITE);
            assert_eq!(a.len(), b.len());
            for (x, y) in a.iter().zip(&b) {
                for (p, q) in x.colors.iter().zip(&y.colors) {
                    for (u, v) in [(p.r, q.r), (p.g, q.g), (p.b, q.b)] {
                        assert!(u.abs_diff(v) <= 1, "{p:?} vs {q:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn rsp_eligibility_follows_what_the_overlay_can_draw() {
        let mut blob = cube_tmdl();
        let mut b = std::vec::Vec::new();
        f32s(&mut b, &[0.0, 0.0, 0.0, 0.87]);
        section(&mut blob, b"BNDS", &b);
        let cube = Mesh::from_tmdl(&blob).unwrap();
        let screen = Vec2::new(320.0, 240.0);
        let ctx = TnlContext::new(&Camera3::default(), &DEFAULT_LIGHT, screen);
        let at = |z: f32| {
            Mat34::from_rotation_scale_translation(
                Vec3::ZERO,
                Vec3::new(1.0, 1.0, 1.0),
                Vec3::new(0.0, 0.0, z),
            )
        };
        let plain = ModelParams::DEFAULT;
        // In front of the camera (eye at z = -5), whole sphere inside.
        let d = rsp_eligible(&ctx, &cube, &at(0.0), &plain).expect("eligible");
        assert!(d.cull_back && d.ambient == DEFAULT_LIGHT.ambient);
        // Crossing the near plane (clipping needed): CPU path.
        assert!(rsp_eligible(&ctx, &cube, &at(-4.6), &plain).is_none());
        // What the overlay lacks: CPU path.
        let see_through = ModelParams::tinted(Color::rgba(255, 255, 255, 200));
        assert!(rsp_eligible(&ctx, &cube, &at(0.0), &see_through).is_none());
        // Flat: the flat copy (face normals), lit in model space under a
        // rotation and per-axis scale; a mirror flips the faces: CPU path.
        let flat = ModelParams {
            shading: Shading::Flat,
            ..plain
        };
        assert!(rsp_eligible(&ctx, &cube, &at(0.0), &flat).is_some());
        let squashed = Mat34::from_rotation_scale_translation(
            Vec3::new(0.2, 0.5, 0.0),
            Vec3::new(1.0, 0.5, 0.8),
            Vec3::ZERO,
        );
        assert!(rsp_eligible(&ctx, &cube, &squashed, &flat).is_some());
        let mirrored = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(-1.0, 1.0, 1.0),
            Vec3::ZERO,
        );
        assert_eq!(
            rsp_check(&ctx, &cube, &mirrored, &flat),
            Err(RspReject::NonUniformScale)
        );
        // Emissive and colored light: per-channel terms, white light without
        // emissive: none (the overlay's single-intensity command).
        assert!(rsp_eligible(&ctx, &cube, &at(0.0), &plain).is_some());
        assert_eq!(rsp_color(&ctx, &plain), None);
        let glow = ModelParams {
            emissive: Color::rgb(20, 0, 0),
            ..plain
        };
        assert!(rsp_eligible(&ctx, &cube, &at(0.0), &glow).is_some());
        let c = rsp_color(&ctx, &glow).unwrap();
        assert_eq!(c.emissive, [20, 0, 0]);
        assert_eq!(c.ambient, [DEFAULT_LIGHT.ambient; 3]);
        let warm = Light {
            color: Color::rgb(255, 150, 70),
            ..DEFAULT_LIGHT
        };
        let warm_ctx = TnlContext::new(&Camera3::default(), &warm, screen);
        assert!(rsp_eligible(&warm_ctx, &cube, &at(0.0), &plain).is_some());
        let c = rsp_color(&warm_ctx, &plain).unwrap();
        assert!(
            c.diffuse[0] > c.diffuse[1] && c.diffuse[1] > c.diffuse[2],
            "{c:?}"
        );
        let unlit_warm = ModelParams {
            shading: Shading::Unlit,
            ..plain
        };
        assert!(rsp_eligible(&warm_ctx, &cube, &at(0.0), &unlit_warm).is_some());
        assert_eq!(
            rsp_color(&warm_ctx, &unlit_warm),
            None,
            "unlit draws ignore the light's color"
        );
        let fog = Light {
            fog: Fog {
                color: Color::BLACK,
                near: 1.0,
                far: 9.0,
            },
            ..DEFAULT_LIGHT
        };
        let fogged = TnlContext::new(&Camera3::default(), &fog, screen);
        // Fog: the cube's edges (1.4 units at most) span less than DEPTH_SPLIT, so the
        // CPU path wouldn't split them: the overlay fogs it per vertex.
        assert!(rsp_eligible(&fogged, &cube, &at(0.0), &plain).is_some());
        let c = rsp_color(&fogged, &plain).unwrap();
        assert!(c.fog.on && c.fog.near == 1.0 && c.fog.far == 9.0);
        assert!(!rsp_color(&warm_ctx, &plain).unwrap().fog.on);
        // Stretched to 3 units deep, inside the fog band: the CPU splits it.
        let long = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(1.0, 1.0, 3.0),
            Vec3::ZERO,
        );
        assert_eq!(
            rsp_check(&fogged, &cube, &long, &plain),
            Err(RspReject::Fog)
        );
        // The same draw wholly before the fog's start: one factor, no split.
        let late = Light {
            fog: Fog {
                near: 8.0,
                far: 20.0,
                ..fog.fog
            },
            ..fog
        };
        let late_ctx = TnlContext::new(&Camera3::default(), &late, screen);
        assert!(rsp_check(&late_ctx, &cube, &long, &plain).is_ok());
        // Fixed-point range: too far, or a huge scale, stays on the CPU.
        assert!(rsp_eligible(&ctx, &cube, &at(20_000.0), &plain).is_none());
        let huge = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(5_000.0, 5_000.0, 5_000.0),
            Vec3::new(0.0, 0.0, 30_000.0),
        );
        assert!(rsp_eligible(&ctx, &cube, &huge, &plain).is_none());
        // Double-sided: the overlay draws back faces (no cull).
        let both = ModelParams {
            double_sided: true,
            ..plain
        };
        assert!(
            !rsp_eligible(&ctx, &cube, &at(0.0), &both)
                .unwrap()
                .cull_back
        );
        // Unlit: no light, full ambient.
        let u = ModelParams {
            shading: Shading::Unlit,
            ..plain
        };
        assert_eq!(
            rsp_eligible(&ctx, &cube, &at(0.0), &u).unwrap().ambient,
            1.0
        );
        // A textured mesh has an RSP copy (the textured overlay), and draws
        // whose edges the CPU wouldn't split go to it.
        let mut tex_blob = textured_cube();
        let mut b = std::vec::Vec::new();
        f32s(&mut b, &[0.0, 0.0, 0.0, 0.87]);
        section(&mut tex_blob, b"BNDS", &b);
        let tex = Mesh::from_tmdl(&tex_blob).unwrap();
        assert!(rsp_mesh_supported(&tex));
        assert!(rsp_eligible(&ctx, &tex, &at(0.0), &plain).is_some());
        let deep = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(1.0, 1.0, 4.0),
            Vec3::ZERO,
        );
        assert_eq!(
            rsp_check(&ctx, &tex, &deep, &plain),
            Err(RspReject::Textured)
        );
    }

    #[test]
    fn rigid_meshes_go_to_the_rsp_a_part_per_joint() {
        let screen = Vec2::new(320.0, 240.0);
        let ctx = TnlContext::new(&Camera3::default(), &DEFAULT_LIGHT, screen);
        let id = Mat34::IDENTITY;
        // A triangle across two joints: the T&L's whole mesh, on the CPU.
        let spanning_blob = skinned_cube();
        let spanning = Mesh::from_tmdl(&spanning_blob).unwrap();
        assert_eq!(rsp_rigid_check(&spanning), Err(RspReject::Skinned));
        let plain = ModelParams::DEFAULT;
        assert_eq!(
            rsp_plan(&ctx, &spanning, &id, &plain),
            Err(RspReject::Skinned)
        );
        // Each face on one joint: two parts, every triangle drawn once.
        let blob = rigid_cube();
        let rigid = Mesh::from_tmdl(&blob).unwrap();
        assert_eq!(rsp_rigid_check(&rigid), Ok(()));
        assert_eq!(rsp_plan(&ctx, &rigid, &id, &plain), Ok((2, 12)));
        // Recolored slots keep the parts on the RSP (GitHub #122: a crowd of
        // animated characters, each its own palette).
        let mut slotted_blob = blob.clone();
        section(
            &mut slotted_blob,
            b"SLOT",
            &std::vec![2u8; rigid.vertex_count],
        );
        let slotted = Mesh::from_tmdl(&slotted_blob).unwrap();
        let recolored = ModelParams {
            palette: Some([Color::rgb(200, 40, 40); 4]),
            ..plain
        };
        assert!(slotted.has_slots());
        assert_eq!(rsp_plan(&ctx, &slotted, &id, &recolored), Ok((2, 12)));
        let mut parts = 0;
        for j in 0..2 {
            rsp_part_split(&rigid, j, &mut |_, t| parts += t.len());
        }
        assert_eq!(parts, 12);
        // Posed: joint 1 slides 4 units along +X (half a second into the
        // one-shot clip), its part with it.
        let slid = ModelParams {
            anim: Some(AnimRef::new(ClipId::from_name("slide"), 1.0)),
            ..plain
        };
        let mut joints = [Mat34::IDENTITY; MAX_JOINTS];
        rigid.pose(slid.anim, &mut joints);
        let bounds: [Option<(Vec3, f32)>; MAX_JOINTS] =
            core::array::from_fn(|j| rsp_part_bounds(&rigid, j));
        let mut out = [RspPart {
            joint: 0,
            model: id,
            mv: id,
            draw: RspDraw {
                light: Vec3::ZERO,
                ambient: 1.0,
                cull_back: true,
            },
        }; MAX_JOINTS];
        // A decal's parts need the CPU's depth shift: none on the RSP, by the
        // draw's own rule and by the plan.
        let decal = ModelParams {
            flags: crate::DrawFlags::DECAL,
            ..slid
        };
        assert_eq!(
            rsp_rigid_draws(&ctx, &rigid, &id, &decal, &joints, &bounds, &mut out),
            Err(RspReject::Decal)
        );
        assert_eq!(rsp_plan(&ctx, &rigid, &id, &decal), Err(RspReject::Decal));
        let n = rsp_rigid_draws(&ctx, &rigid, &id, &slid, &joints, &bounds, &mut out).unwrap();
        assert_eq!(n, 2);
        assert!(
            (out[1].model.m[0][3] - 4.0).abs() < 1e-4,
            "{:?}",
            out[1].model
        );
        // A part wholly off screen is left out (joint 0 far left, joint 1
        // slid back into view); behind the camera, both. One across the near
        // plane keeps the whole draw on the CPU.
        let left = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::ONE,
            Vec3::new(-9.0, 0.0, 0.0),
        );
        let n = rsp_rigid_draws(&ctx, &rigid, &left, &slid, &joints, &bounds, &mut out);
        assert_eq!(n, Ok(1));
        assert_eq!(out[0].joint, 1);
        let behind = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::ONE,
            Vec3::new(0.0, 0.0, -9.0),
        );
        assert_eq!(rsp_plan(&ctx, &rigid, &behind, &plain), Ok((0, 0)));
        let near = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::ONE,
            Vec3::new(0.0, 0.0, -4.7),
        );
        assert_eq!(
            rsp_plan(&ctx, &rigid, &near, &plain),
            Err(RspReject::NearPlane)
        );
    }

    #[test]
    fn layout_rebuilds_the_same_mesh() {
        for blob in [cube_tmdl(), skinned_cube(), textured_cube()] {
            let parsed = Mesh::from_tmdl(&blob).unwrap();
            let rebuilt = Mesh::from_layout(&blob, &parsed.layout(&blob));
            assert_eq!(format!("{parsed:?}"), format!("{rebuilt:?}"));
        }
    }

    #[test]
    fn tmdl_rejects_garbage() {
        assert!(matches!(Mesh::from_tmdl(b"nope"), Err(MeshError::BadMagic)));
        let mut blob = cube_tmdl();
        blob.truncate(40);
        assert!(matches!(Mesh::from_tmdl(&blob), Err(MeshError::Truncated)));
    }

    /// Roda o tessellate coletando os triângulos emitidos.
    fn collect(
        mesh: &Mesh,
        model: &Mat34,
        camera: &Camera3,
        tint: Color,
    ) -> std::vec::Vec<ScreenTri> {
        let mut v = std::vec::Vec::new();
        tessellate(
            mesh,
            model,
            camera,
            &DEFAULT_LIGHT,
            &ModelParams::tinted(tint),
            Vec2::new(320.0, 240.0),
            &mut |t| v.push(t),
        );
        v
    }

    fn collect_with(
        mesh: &Mesh,
        model: &Mat34,
        light: &Light,
        params: &ModelParams,
    ) -> std::vec::Vec<ScreenTri> {
        let mut v = std::vec::Vec::new();
        tessellate(
            mesh,
            model,
            &Camera3::default(),
            light,
            params,
            Vec2::new(320.0, 240.0),
            &mut |t| v.push(t),
        );
        v
    }

    fn section(blob: &mut std::vec::Vec<u8>, tag: &[u8; 4], body: &[u8]) {
        blob.extend_from_slice(tag);
        blob.extend_from_slice(&(body.len() as u32).to_le_bytes());
        blob.extend_from_slice(body);
    }

    fn f32s(out: &mut std::vec::Vec<u8>, vals: &[f32]) {
        for v in vals {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    /// Cube with a 2-joint skeleton: joint 0 (root) owns the bottom half of
    /// the vertices, joint 1 (child) the top half; one looping clip "lift"
    /// raising joint 1 by 2 units over one second.
    fn skinned_cube() -> std::vec::Vec<u8> {
        let mesh_blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&mesh_blob).unwrap();
        rig_cube(&|i| (mesh.position(i).y > 0.0) as u8)
    }

    /// The cube rigged rigidly: each face (4 vertices) on one joint, the
    /// first three faces on joint 0 and the rest on joint 1.
    fn rigid_cube() -> std::vec::Vec<u8> {
        rig_cube(&|i| (i / 12) as u8)
    }

    /// The cube with a 2-joint skeleton (vertex `i` on `joint(i)`) and its
    /// clips "lift" (joint 1 rises) and "slide" (joint 1 moves along +X).
    fn rig_cube(joint: &dyn Fn(usize) -> u8) -> std::vec::Vec<u8> {
        let mut blob = cube_tmdl();
        let mesh_blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&mesh_blob).unwrap();
        let mut skel = std::vec::Vec::new();
        skel.extend_from_slice(&2u32.to_le_bytes());
        for i in 0..mesh.vertex_count {
            skel.push(joint(i));
        }
        let ident = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let rest = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
        for parent in [-1i32, 0] {
            skel.extend_from_slice(&parent.to_le_bytes());
            f32s(&mut skel, &ident);
            f32s(&mut skel, &rest);
        }
        section(&mut blob, b"SKEL", &skel);
        let mut anim = std::vec::Vec::new();
        anim.extend_from_slice(&2u32.to_le_bytes());
        anim.extend_from_slice(&ClipId::from_name("lift").0.to_le_bytes());
        f32s(&mut anim, &[2.0]); // fps
        anim.extend_from_slice(&3u32.to_le_bytes()); // frames
        anim.extend_from_slice(&1u32.to_le_bytes()); // loop
        for f in 0..3 {
            for j in 0..2 {
                let y = if j == 1 { f as f32 } else { 0.0 };
                f32s(&mut anim, &[0.0, y, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
            }
        }
        // "slide": one-shot, joint 1 moves along +X by 4 per frame.
        anim.extend_from_slice(&ClipId::from_name("slide").0.to_le_bytes());
        f32s(&mut anim, &[1.0]); // fps
        anim.extend_from_slice(&2u32.to_le_bytes()); // frames
        anim.extend_from_slice(&0u32.to_le_bytes()); // once
        for f in 0..2 {
            for j in 0..2 {
                let x = if j == 1 { 4.0 * f as f32 } else { 0.0 };
                f32s(&mut anim, &[x, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
            }
        }
        section(&mut blob, b"ANIM", &anim);
        blob
    }

    /// The unit cube with planar UVs (u = x + 0.5, v = y + 0.5) and a
    /// default texture.
    fn textured_cube() -> std::vec::Vec<u8> {
        let mut blob = cube_tmdl();
        let mesh_blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&mesh_blob).unwrap();
        let mut uv = std::vec::Vec::new();
        for i in 0..mesh.vertex_count {
            let p = mesh.position(i);
            f32s(&mut uv, &[p.x + 0.5, p.y + 0.5]);
        }
        section(&mut blob, b"TXUV", &uv);
        section(&mut blob, b"TXID", &SpriteId(42).0.to_le_bytes());
        blob
    }

    #[test]
    fn textured_meshes_carry_uvs_and_view_depth() {
        let blob = textured_cube();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert!(mesh.has_uvs());
        assert_eq!(mesh.default_texture(), Some(SpriteId(42)));
        assert_eq!(mesh.texture_for(&ModelParams::DEFAULT), Some(SpriteId(42)));
        let over = ModelParams {
            texture: Some(SpriteId(7)),
            ..ModelParams::DEFAULT
        };
        assert_eq!(mesh.texture_for(&over), Some(SpriteId(7)));
        // A mesh without UVs never samples a texture.
        let plain = cube_tmdl();
        assert_eq!(Mesh::from_tmdl(&plain).unwrap().texture_for(&over), None);

        let tris = collect(&mesh, &Mat34::IDENTITY, &Camera3::default(), Color::WHITE);
        assert!(!tris.is_empty());
        for t in &tris {
            for k in 0..3 {
                let ok = |x: f32| (-1e-4..=1.0001).contains(&x);
                assert!(ok(t.uv[k].x) && ok(t.uv[k].y), "{:?}", t.uv[k]);
                // Camera at z = -5 looking at a unit cube: depth ~4.5..5.5.
                assert!((4.4..5.6).contains(&t.w[k]), "w = {}", t.w[k]);
                // z and w agree: z = 1 - NEAR / w.
                assert!((t.z[k] - (1.0 - NEAR / t.w[k])).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn clipping_interpolates_uvs() {
        // A long textured slab crossing the near plane: clipped vertices
        // get UVs between their edge endpoints, never outside 0..1 here.
        let blob = textured_cube();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let model = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(1.0, 1.0, 40.0),
            Vec3::new(0.0, -1.5, 0.0),
        );
        let camera = Camera3 {
            eye: Vec3::new(0.0, 0.0, 0.0),
            target: Vec3::new(0.0, -0.2, 1.0),
            fov_y: 1.0,
            ..Camera3::DEFAULT
        };
        let tris = collect(&mesh, &model, &camera, Color::WHITE);
        assert!(!tris.is_empty());
        for t in &tris {
            for k in 0..3 {
                assert!(t.w[k] >= NEAR * 0.999, "clipped at the near plane");
                assert!((-1e-4..=1.0001).contains(&t.uv[k].x), "{:?}", t.uv[k]);
            }
        }
    }

    #[test]
    fn cube_in_front_produces_visible_tris() {
        let blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let out = collect(&mesh, &Mat34::IDENTITY, &Camera3::default(), Color::WHITE);
        // A cube facing the camera: between 1 and 3 visible faces = 2..6
        // tris (the unit cube's edges never trip the depth subdivision).
        assert!((2..=6).contains(&out.len()), "visible tris: {}", out.len());
        for tri in &out {
            for p in tri.pts {
                assert!((0.0..320.0).contains(&p.x) && (0.0..240.0).contains(&p.y));
            }
        }
    }

    #[test]
    fn ground_crossing_the_near_plane_is_clipped_not_dropped() {
        // A big flat "ground" passing under the camera used to vanish
        // entirely (any vertex behind the near plane dropped the triangle).
        let blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        // 40x1x40 slab whose top face is just below the camera and extends
        // far behind it.
        let model = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(40.0, 1.0, 40.0),
            Vec3::new(0.0, -1.5, 0.0),
        );
        let camera = Camera3 {
            eye: Vec3::new(0.0, 0.0, -5.0),
            target: Vec3::ZERO,
            ..Default::default()
        };
        // Translucent, so the split policy applies.
        let out = collect(&mesh, &model, &camera, Color::rgba(255, 255, 255, 128));
        assert!(!out.is_empty(), "near-crossing ground vanished");
        // Depth subdivision: the receding floor must arrive as depth-thin
        // strips, not one giant triangle pair.
        assert!(out.len() > 6, "floor not subdivided: {} tris", out.len());
        // Opaque, the same floor is clipped but not subdivided: the
        // z-buffer gets the same depth from the whole triangle.
        let opaque = collect(&mesh, &model, &camera, Color::WHITE);
        assert!(!opaque.is_empty() && opaque.len() < out.len());
        // Guard band keeps every projected coordinate bounded (the N64 RDP
        // works in fixed point; huge offscreen coordinates overflow it).
        for tri in &out {
            for p in tri.pts {
                assert!(
                    p.x.abs() <= 320.0 * 2.0 && p.y.abs() <= 240.0 * 2.0,
                    "unbounded coord {p:?}"
                );
            }
        }
    }

    #[test]
    fn farther_mesh_sorts_behind_a_nearer_one() {
        // depth = farthest vertex: every triangle of a cube 6 units behind
        // another must carry a strictly larger sort key.
        let blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let camera = Camera3::default();
        let near = collect(&mesh, &Mat34::IDENTITY, &camera, Color::WHITE);
        let far_model =
            Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(0.0, 0.0, 6.0));
        let far = collect(&mesh, &far_model, &camera, Color::WHITE);
        assert!(!near.is_empty() && !far.is_empty());
        let near_max = near.iter().map(|t| t.depth).fold(0.0f32, f32::max);
        let far_min = far.iter().map(|t| t.depth).fold(f32::MAX, f32::min);
        assert!(
            near_max < far_min,
            "near max {near_max} vs far min {far_min}"
        );
    }

    #[test]
    fn behind_camera_is_dropped() {
        let blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let camera = Camera3 {
            eye: Vec3::new(0.0, 0.0, -5.0),
            target: Vec3::new(0.0, 0.0, -10.0),
            ..Default::default()
        };
        let out = collect(&mesh, &Mat34::IDENTITY, &camera, Color::WHITE);
        assert!(out.is_empty());
    }

    #[test]
    fn tint_multiplies_vertex_colors() {
        let blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let camera = Camera3::default();
        let white = collect(&mesh, &Mat34::IDENTITY, &camera, Color::WHITE);
        let dark = collect(&mesh, &Mat34::IDENTITY, &camera, Color::rgb(128, 128, 128));
        assert_eq!(white.len(), dark.len());
        assert!(!white.is_empty());
        // Every emitted channel is (rounding aside) halved by the 50% tint.
        for (w, d) in white.iter().zip(dark.iter()) {
            for (cw, cd) in w.colors.iter().zip(d.colors.iter()) {
                assert!((cd.r as i32 - cw.r as i32 / 2).abs() <= 2);
                assert!((cd.g as i32 - cw.g as i32 / 2).abs() <= 2);
                assert!((cd.b as i32 - cw.b as i32 / 2).abs() <= 2);
                assert_eq!(cd.a, cw.a, "alpha tinted only by tint.a");
            }
        }
    }

    #[test]
    fn lighting_darkens_faces_away_from_the_light() {
        let blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        // Light straight down: the top face (+Y) is lit, the bottom is
        // ambient-only.
        let light = Light {
            dir: Vec3::new(0.0, -1.0, 0.0),
            ambient: 0.2,
            ..DEFAULT_LIGHT
        };
        let model = Mat34::IDENTITY;
        // Top face verts are indices 20..24 (face 5), bottom 16..20.
        let shade_of = |i: usize| {
            let n = model.transform_dir(mesh.normal(i)).normalized();
            let d = (-n.dot(light.dir.normalized())).max(0.0);
            light.ambient + (1.0 - light.ambient) * d
        };
        assert!(shade_of(20) > 0.9);
        assert!(shade_of(16) < 0.3);
    }

    #[test]
    fn unknown_sections_are_skipped_and_bad_ones_rejected() {
        let mut blob = cube_tmdl();
        section(&mut blob, b"ZZZZ", &[1, 2, 3]);
        assert!(Mesh::from_tmdl(&blob).is_ok());
        let mut bad = cube_tmdl();
        bad.extend_from_slice(b"BNDS");
        bad.extend_from_slice(&100u32.to_le_bytes()); // longer than the blob
        assert_eq!(Mesh::from_tmdl(&bad).unwrap_err(), MeshError::BadSection);
    }

    #[test]
    fn bounds_cull_skips_meshes_outside_the_frustum() {
        let mut blob = cube_tmdl();
        let mut b = std::vec::Vec::new();
        f32s(&mut b, &[0.0, 0.0, 0.0, 0.87]);
        section(&mut blob, b"BNDS", &b);
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert_eq!(mesh.bounds(), Some((Vec3::ZERO, 0.87)));
        let camera = Camera3::default();
        // Visible: identical output with and without bounds.
        let plain_blob = cube_tmdl();
        let plain = Mesh::from_tmdl(&plain_blob).unwrap();
        assert_eq!(
            collect(&mesh, &Mat34::IDENTITY, &camera, Color::WHITE).len(),
            collect(&plain, &Mat34::IDENTITY, &camera, Color::WHITE).len()
        );
        // Far to the side: culled before any per-triangle work.
        let side = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::ONE,
            Vec3::new(40.0, 0.0, 0.0),
        );
        assert!(collect(&mesh, &side, &camera, Color::WHITE).is_empty());
    }

    #[test]
    fn unlit_ignores_the_light_and_emissive_adds() {
        let mesh_blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&mesh_blob).unwrap();
        let dark = Light {
            ambient: 0.0,
            dir: Vec3::new(0.0, 0.0, -1.0), // travels toward the camera: lights nothing visible
            ..DEFAULT_LIGHT
        };
        let unlit = ModelParams {
            shading: Shading::Unlit,
            ..ModelParams::DEFAULT
        };
        for tri in collect_with(&mesh, &Mat34::IDENTITY, &dark, &unlit) {
            for c in tri.colors {
                assert!(c.r.max(c.g).max(c.b) >= 229, "unlit got darkened: {c:?}");
            }
        }
        let glow = ModelParams {
            emissive: Color::rgb(0, 0, 100),
            ..ModelParams::DEFAULT
        };
        let lit = collect_with(&mesh, &Mat34::IDENTITY, &dark, &ModelParams::DEFAULT);
        let glowing = collect_with(&mesh, &Mat34::IDENTITY, &dark, &glow);
        for (a, b) in lit.iter().zip(glowing.iter()) {
            assert_eq!(b.colors[0].b, a.colors[0].b.saturating_add(100));
        }
    }

    #[test]
    fn flat_shading_gives_one_color_per_triangle() {
        let mesh_blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&mesh_blob).unwrap();
        let flat = ModelParams {
            shading: Shading::Flat,
            ..ModelParams::DEFAULT
        };
        let model =
            Mat34::from_rotation_scale_translation(Vec3::new(0.4, 0.7, 0.0), Vec3::ONE, Vec3::ZERO);
        let out = collect_with(&mesh, &model, &DEFAULT_LIGHT, &flat);
        assert!(!out.is_empty());
        for tri in out {
            assert_eq!(tri.colors[0], tri.colors[1]);
            assert_eq!(tri.colors[1], tri.colors[2]);
        }
    }

    #[test]
    fn fog_pulls_far_geometry_toward_the_fog_color() {
        let mesh_blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&mesh_blob).unwrap();
        let foggy = Light {
            fog: Fog {
                color: Color::rgb(255, 0, 255),
                near: 1.0,
                far: 2.0, // the cube sits ~4.5 away: fully fogged
            },
            ..DEFAULT_LIGHT
        };
        for tri in collect_with(&mesh, &Mat34::IDENTITY, &foggy, &ModelParams::DEFAULT) {
            for c in tri.colors {
                assert_eq!((c.r, c.g, c.b), (255, 0, 255));
                assert_eq!(c.a, 255, "fog keeps alpha");
            }
        }
    }

    #[test]
    fn back_faces_are_dropped_before_clipping_and_splitting() {
        // A long floor slab seen from above: its top and near side face the
        // camera, the bottom, far side and both ends do not (8 triangles).
        // The bottom spans the same depth as the top, so splitting it first
        // would cull a pile of pieces; it must cost one test per triangle.
        let blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let slab = crate::Transform3 {
            position: Vec3::new(0.0, -1.5, 6.0),
            rotation: Vec3::ZERO,
            scale: Vec3::new(12.0, 1.0, 16.0),
        }
        .matrix();
        let mut tris = std::vec::Vec::new();
        // Translucent: split_policy keeps the depth splits on.
        let stats = tessellate(
            &mesh,
            &slab,
            &Camera3::default(),
            &DEFAULT_LIGHT,
            &ModelParams::tinted(Color::rgba(255, 255, 255, 200)),
            Vec2::new(320.0, 240.0),
            &mut |t| tris.push(t),
        );
        assert_eq!(stats.tris_in, 12);
        assert_eq!(stats.backfaced, 8, "{stats:?}");
        assert!(stats.splits > 0, "the top still splits: {stats:?}");
        assert_eq!(stats.emitted as usize, tris.len());
        for t in &tris {
            let p = t.pts;
            let area =
                (p[1].x - p[0].x) * (p[2].y - p[0].y) - (p[2].x - p[0].x) * (p[1].y - p[0].y);
            assert!(area > 0.0, "only front faces reach the backend");
        }
    }

    #[test]
    fn double_sided_draws_back_faces() {
        let mesh_blob = cube_tmdl();
        let mesh = Mesh::from_tmdl(&mesh_blob).unwrap();
        let one = collect_with(
            &mesh,
            &Mat34::IDENTITY,
            &DEFAULT_LIGHT,
            &ModelParams::DEFAULT,
        );
        let both = collect_with(
            &mesh,
            &Mat34::IDENTITY,
            &DEFAULT_LIGHT,
            &ModelParams {
                double_sided: true,
                ..ModelParams::DEFAULT
            },
        );
        assert!(both.len() > one.len(), "{} vs {}", both.len(), one.len());
        for tri in both {
            let p = tri.pts;
            let area =
                (p[1].x - p[0].x) * (p[2].y - p[0].y) - (p[2].x - p[0].x) * (p[1].y - p[0].y);
            assert!(area > 0.0, "flipped back faces must arrive front-facing");
        }
    }

    #[test]
    fn skeleton_parses_and_clips_are_listed() {
        let blob = skinned_cube();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert_eq!(mesh.joint_count(), 2);
        assert_eq!(mesh.clip_count(), 2);
        let clip = mesh.find_clip(ClipId::from_name("lift")).unwrap();
        assert!(clip.looping);
        assert_eq!(clip.frame_count, 3);
        assert!((clip.duration() - 1.0).abs() < 1e-6);
        assert!(mesh.find_clip(ClipId::from_name("nope")).is_none());
    }

    #[test]
    fn smooth_skinning_blends_two_joints() {
        // The skinned cube with every top vertex (joint 1) blended 50%
        // back toward joint 0: lifting joint 1 by 1 moves them by 0.5.
        let rigid_blob = skinned_cube();
        let mut smooth_blob = skinned_cube();
        let mesh = Mesh::from_tmdl(&rigid_blob).unwrap();
        let mut skw2 = std::vec::Vec::new();
        for i in 0..mesh.vertex_count {
            if mesh.joint_of(i) == 1 {
                skw2.extend_from_slice(&[0, 128]);
            } else {
                skw2.extend_from_slice(&[0, 0]);
            }
        }
        section(&mut smooth_blob, b"SKW2", &skw2);
        let smooth = Mesh::from_tmdl(&smooth_blob).unwrap();
        assert!(smooth.has_blend() && !mesh.has_blend());
        let top = mesh.joint_of_first(1).unwrap();
        let (j2, w) = smooth.blend_of(top).unwrap();
        assert_eq!(j2, 0);
        assert!((w - 128.0 / 255.0).abs() < 1e-6);
        // Same pose (lift 1 unit), drawn rigid vs smooth: the top edge of
        // the smooth one sits lower on screen (larger y).
        let params = ModelParams {
            anim: Some(AnimRef::new(ClipId::from_name("lift"), 0.5)),
            ..ModelParams::DEFAULT
        };
        let top_y = |m: &Mesh| {
            let mut tris = std::vec::Vec::new();
            tessellate(
                m,
                &Mat34::IDENTITY,
                &Camera3::default(),
                &DEFAULT_LIGHT,
                &params,
                Vec2::new(320.0, 240.0),
                &mut |t| tris.push(t),
            );
            tris.iter()
                .flat_map(|t| t.pts)
                .map(|p| p.y)
                .fold(f32::MAX, f32::min)
        };
        let (r, sm) = (top_y(&mesh), top_y(&smooth));
        assert!(sm > r + 1.0, "smooth top {sm} vs rigid {r}");
        // A blend toward a joint that does not exist is rejected.
        let mut bad = skinned_cube();
        let mut b = std::vec::Vec::new();
        for _ in 0..mesh.vertex_count {
            b.extend_from_slice(&[9, 255]);
        }
        section(&mut bad, b"SKW2", &b);
        assert_eq!(Mesh::from_tmdl(&bad).unwrap_err(), MeshError::BadSection);
    }

    #[test]
    fn a_second_coordinate_is_two_numbers_a_vertex() {
        let mut blob = cube_tmdl();
        let n = Mesh::from_tmdl(&blob).unwrap().vertex_count;
        assert_eq!(Mesh::from_tmdl(&blob).unwrap().uv2(0), None);
        let pairs: std::vec::Vec<u8> = (0..n)
            .flat_map(|i| [i as f32, -(i as f32) * 0.5])
            .flat_map(f32::to_le_bytes)
            .collect();
        section(&mut blob, b"UV2 ", &pairs);
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let last = (n - 1) as f32;
        assert_eq!(mesh.uv2(n - 1), Some(Vec2::new(last, -last * 0.5)));
        let again = Mesh::from_layout(&blob, &mesh.layout(&blob));
        assert_eq!(again.uv2(2), Some(Vec2::new(2.0, -1.0)));
        let mut short = cube_tmdl();
        section(&mut short, b"UV2 ", &pairs[..n * 8 - 4]);
        assert!(Mesh::from_tmdl(&short).is_err());
    }

    #[test]
    fn march_weights_are_a_byte_a_vertex() {
        let mut blob = cube_tmdl();
        let n = Mesh::from_tmdl(&blob).unwrap().vertex_count;
        assert!(!Mesh::from_tmdl(&blob).unwrap().has_march_weights());
        assert_eq!(Mesh::from_tmdl(&blob).unwrap().march_weight(0), 255);
        let weights: std::vec::Vec<u8> = (0..n).map(|i| i as u8).collect();
        section(&mut blob, b"RLFW", &weights);
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        assert!(mesh.has_march_weights());
        assert_eq!(mesh.march_weight(n - 1), (n - 1) as u8);
        // A skinned mesh marches whole.
        let mut skinned = skinned_cube();
        let n_skinned = Mesh::from_tmdl(&skinned).unwrap().vertex_count;
        section(&mut skinned, b"RLFW", &std::vec![0; n_skinned]);
        let skinned = Mesh::from_tmdl(&skinned).unwrap();
        assert!(!skinned.has_march_weights());
        assert_eq!(skinned.march_weight(0), 255);
        let again = Mesh::from_layout(&blob, &mesh.layout(&blob));
        assert_eq!(again.march_weight(1), 1);
        let mut bad = cube_tmdl();
        section(&mut bad, b"RLFW", &weights[..n - 1]);
        assert_eq!(Mesh::from_tmdl(&bad).unwrap_err(), MeshError::BadSection);
    }

    #[test]
    fn crossfade_interpolates_between_clips() {
        let blob = skinned_cube();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let lift = ClipId::from_name("lift");
        let slide = ClipId::from_name("slide");
        let pose = |a: AnimRef| {
            let mut m = [Mat34::IDENTITY; MAX_JOINTS];
            mesh.pose(Some(a), &mut m);
            (m[1].m[0][3], m[1].m[1][3])
        };
        // lift @0.5 s = frame 1 (y = 1); slide @1 s = last frame (x = 4).
        let base = AnimRef::new(lift, 0.5);
        assert_eq!(pose(base), (0.0, 1.0));
        assert_eq!(pose(base.blend_to(slide, 1.0, 0.0)), (0.0, 1.0));
        assert_eq!(pose(base.blend_to(slide, 1.0, 1.0)), (4.0, 0.0));
        let (x, y) = pose(base.blend_to(slide, 1.0, 0.25));
        assert!((x - 1.0).abs() < 1e-5 && (y - 0.75).abs() < 1e-5, "{x} {y}");
        // Weights clamp; an unknown blend clip leaves the main clip alone.
        assert_eq!(pose(base.blend_to(slide, 1.0, 7.0)), (4.0, 0.0));
        assert_eq!(pose(base.blend_to(ClipId(1), 0.0, 0.5)), (0.0, 1.0));
    }

    #[test]
    fn layered_poses_mask_add_and_inertialize() {
        use crate::anim::{AnimPose, JointMask, LayerMode, PoseLayer, SampleRole};
        let blob = skinned_cube();
        let lift = ClipId::from_name("lift");
        let slide = ClipId::from_name("slide");
        let at = |table: &[AnimPose], a: AnimRef| {
            let mesh = Mesh::from_tmdl(&blob).unwrap().with_poses(table);
            let mut m = [Mat34::IDENTITY; MAX_JOINTS];
            assert_eq!(mesh.pose_world(Some(a), &mut m), 2);
            (m[1].m[0][3], m[1].m[1][3])
        };
        let near = |a: (f32, f32), b: (f32, f32)| {
            assert!(
                (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5,
                "{a:?} vs {b:?}"
            )
        };
        // A slot with no table: the AnimRef's own clips.
        let slot = AnimRef {
            pose: 1,
            ..AnimRef::new(lift, 0.5)
        };
        near(at(&[], slot), (0.0, 1.0));
        // One layer of two clips: the crossfade's pose.
        let mut two = AnimPose::EMPTY;
        two.push(0, SampleRole::Pose, lift, 0.5, 0.75);
        two.push(0, SampleRole::Pose, slide, 1.0, 0.25);
        near(at(&[two], slot), (1.0, 0.75));
        near(
            at(&[], AnimRef::new(lift, 0.5).blend_to(slide, 1.0, 0.25)),
            (1.0, 0.75),
        );
        // An override layer: its mask decides.
        let over = |mask: JointMask, mode: LayerMode, w: f32| {
            let mut p = AnimPose::clip(lift, 0.5);
            let l = p
                .add_layer(PoseLayer {
                    mask,
                    mode,
                    weight: w,
                    decay: 0.0,
                })
                .unwrap();
            p.push(l, SampleRole::Pose, slide, 1.0, 1.0);
            p
        };
        near(
            at(&[over(JointMask::NONE, LayerMode::Override, 1.0)], slot),
            (0.0, 1.0),
        );
        near(
            at(&[over(JointMask(0b10), LayerMode::Override, 1.0)], slot),
            (4.0, 0.0),
        );
        near(
            at(&[over(JointMask(0b10), LayerMode::Override, 0.5)], slot),
            (2.0, 0.5),
        );
        // Additive: the slide's motion from its first frame, on the lift.
        near(
            at(&[over(JointMask::ALL, LayerMode::Additive, 0.5)], slot),
            (2.0, 1.0),
        );
        // Inertialized: the slide plays whole, plus the offset from where
        // the lift was to where the slide started, decaying.
        let inert = |decay: f32| {
            let mut p = AnimPose::clip(slide, 1.0);
            p.push(0, SampleRole::From, lift, 0.5, 1.0);
            p.push(0, SampleRole::To, slide, 0.0, 1.0);
            p.layers[0].decay = decay;
            p
        };
        near(at(&[inert(1.0)], slot), (4.0, 1.0));
        near(at(&[inert(0.5)], slot), (4.0, 0.5));
        near(at(&[inert(0.0)], slot), (4.0, 0.0));
        // The slot picks its entry.
        let second = AnimRef { pose: 2, ..slot };
        near(at(&[inert(1.0), two], second), (1.0, 0.75));
        // Out of range: the AnimRef again.
        near(at(&[two], second), (0.0, 1.0));
    }

    #[test]
    fn the_pose_cache_stores_offsets_once_and_poses_bit_for_bit() {
        use crate::anim::{AnimPose, JointMask, LayerMode, PoseLayer, SampleRole};
        let blob = skinned_cube();
        let lift = ClipId::from_name("lift");
        let slide = ClipId::from_name("slide");
        // An inertialized base under an additive layer.
        let pose = |decay: f32, t: f32| {
            let mut p = AnimPose::clip(slide, t);
            p.push(0, SampleRole::From, lift, 0.5, 1.0);
            p.push(0, SampleRole::To, slide, 0.0, 1.0);
            p.layers[0].decay = decay;
            let l = p
                .add_layer(PoseLayer {
                    mask: JointMask::ALL,
                    mode: LayerMode::Additive,
                    weight: 0.5,
                    decay: 0.0,
                })
                .unwrap();
            p.push(l, SampleRole::Pose, lift, t, 1.0);
            p
        };
        let slot = AnimRef {
            pose: 1,
            ..AnimRef::new(lift, 0.5)
        };
        let world = |table: &[AnimPose], cache: &[PoseCacheEntry]| {
            let mesh = Mesh::from_tmdl(&blob)
                .unwrap()
                .with_poses(table)
                .with_pose_cache(cache);
            let mut m = [Mat34::IDENTITY; MAX_JOINTS];
            mesh.pose_world(Some(slot), &mut m);
            m
        };
        let mut cache = PoseCache::new(std::vec![PoseCacheEntry::EMPTY; 2]);
        for (frame, (d, t)) in [(1.0, 0.0), (0.7, 0.3), (0.2, 0.6), (0.0, 0.9)]
            .into_iter()
            .enumerate()
        {
            cache.begin_frame();
            let table = [pose(d, t)];
            let mesh = Mesh::from_tmdl(&blob).unwrap().with_poses(&table);
            cache.prepare(&mesh, Some(slot));
            // The same floats with the cache as without it.
            assert_eq!(world(&table, cache.entries()), world(&table, &[]), "{d}");
            if frame == 0 {
                // The inertial offsets and the additive reference: once.
                assert_eq!((cache.hits, cache.misses), (0, 2));
            }
        }
        // Three more frames read them back (at decay 0 only the additive
        // reference is asked for).
        assert_eq!((cache.hits, cache.misses), (5, 2));
        // Another transition while both entries are in use: no room, the
        // mesh samples it (still the same pose).
        let mut other = pose(0.5, 0.2);
        other.samples[1].time = 0.25;
        let table = [other];
        let mesh = Mesh::from_tmdl(&blob).unwrap().with_poses(&table);
        cache.prepare(&mesh, Some(slot));
        assert_eq!(cache.misses, 2);
        assert_eq!(world(&table, cache.entries()), world(&table, &[]));
        // Two frames later the stale inertial entry makes room.
        cache.begin_frame();
        cache.begin_frame();
        cache.prepare(&mesh, Some(slot));
        assert_eq!(cache.misses, 3);
        assert_eq!(world(&table, cache.entries()), world(&table, &[]));
        // A plain pose (no slot) costs nothing.
        cache.prepare(&mesh, Some(AnimRef::new(lift, 0.1)));
        assert_eq!(cache.misses, 3);
        // The mesh does read the stored values.
        cache.poison();
        assert_ne!(world(&table, cache.entries()), world(&table, &[]));
    }

    #[test]
    fn pose_moves_only_the_joint_owned_vertices() {
        let blob = skinned_cube();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let mut m = [Mat34::IDENTITY; MAX_JOINTS];
        // Bind pose: identity.
        assert_eq!(mesh.pose(None, &mut m), 2);
        assert_eq!(m[1], Mat34::IDENTITY);
        // t = 0.25 s at 2 fps = frame 0.5: joint 1 raised by 0.5.
        let anim = Some(AnimRef::new(ClipId::from_name("lift"), 0.25));
        mesh.pose(anim, &mut m);
        assert!((m[1].m[1][3] - 0.5).abs() < 1e-5);
        assert_eq!(m[0], Mat34::IDENTITY);
        // Looping wraps: t = 1.25 s == t = 0.25 s.
        let mut w = [Mat34::IDENTITY; MAX_JOINTS];
        mesh.pose(Some(AnimRef::new(ClipId::from_name("lift"), 1.25)), &mut w);
        assert!((w[1].m[1][3] - 0.5).abs() < 1e-4);
        // The posed draw differs from the bind-pose draw.
        let camera = Camera3::default();
        let bind = collect(&mesh, &Mat34::IDENTITY, &camera, Color::WHITE);
        let mut posed = std::vec::Vec::new();
        tessellate(
            &mesh,
            &Mat34::IDENTITY,
            &camera,
            &DEFAULT_LIGHT,
            &ModelParams {
                anim,
                ..ModelParams::DEFAULT
            },
            Vec2::new(320.0, 240.0),
            &mut |t| posed.push(t),
        );
        let top = |tris: &[ScreenTri]| {
            tris.iter()
                .flat_map(|t| t.pts)
                .map(|p| p.y)
                .fold(f32::MAX, f32::min)
        };
        assert!(
            top(&posed) < top(&bind) - 1.0,
            "joint 1 should rise on screen"
        );
    }

    #[test]
    fn too_many_joints_is_an_error() {
        let mut blob = cube_tmdl();
        let mut skel = std::vec::Vec::new();
        skel.extend_from_slice(&((POSE_JOINTS + 1) as u32).to_le_bytes());
        section(&mut blob, b"SKEL", &skel);
        assert_eq!(
            Mesh::from_tmdl(&blob).unwrap_err(),
            MeshError::TooManyJoints
        );
    }
}
