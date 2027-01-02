//! The PC native profile's GPU vertex T&L (issue #51, ADR 0016): resident
//! mesh buffers, the per-draw context and joint uniforms, the per-frame
//! instance stream and the instanced draw calls of `shaders_tnl.wgsl`.
//!
//! A draw that `trino_core::render3d::pc_gpu_check` accepts becomes one
//! [`GpuInstance`] (its model and model-view matrices, tint, emissive,
//! palette and flags) pointing at a resident mesh, a [`MeshCtx`] (the light,
//! fog and projection) and a joint block. At each batch flush the pending
//! draws are sorted by pipeline, texture, mesh, context and joints and runs
//! that share all of them become one instanced draw call ([`GpuBatch`]):
//! repeated models (castle64's blocks, Solid Eleven's players' parts, a
//! crowd through `draw_model_instances`) cost one call each, whatever API
//! drew them. The draws are opaque and depth-tested, so their order inside
//! a batch doesn't change the picture (exact depth ties aside).
//!
//! Draws shaded per pixel (a local light reaches them, gloss, wetness)
//! take the lit pipelines (`vs_mesh_lit` / `fs_mesh_lit`): the same vertex
//! work plus the surface the CPU path's lit triangles carry, and the
//! renderer's light sets bound as group 3. Their instance packs the gloss,
//! the light set and the mask of the lights that reach the draw
//! ([`LitDraw`]). Draws whose texture's alpha is a mask
//! ([`super::SpriteAlpha::Cutout`]) take the cutout pipelines: cut at half
//! alpha, opaque and depth-written.
//!
//! Three more passes since ADR 0016 §13 ([`MeshPass`]). **Translucent**
//! draws (a tint or vertex alpha below 255) blend without writing depth,
//! after the batch's opaque draws: each copy is its own item, sorted back
//! to front by [`trino_core::render3d::pc_sort_depth`] and interleaved by
//! the renderer with the CPU path's blended triangles; runs of the same
//! mesh still become one instanced call, and a double-sided run draws its
//! back faces first. **Additive** draws (`Blend::Add`, issue #226) sort in
//! that same stream by the same depth, so their place among the translucent
//! ones is defined; they take one pass whatever their faces, because adding
//! commutes. **Water** surfaces are displaced in the vertex stage
//! (`shaders_tnl_water.wgsl`) and shaded by the CPU path's own per-pixel
//! water (`water.wgsl`), last in the batch.

use super::family::{self, Family};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

use trino_core::render3d::{Mesh, TnlContext};
use trino_core::{Color, DynamicMesh, Mat34, ModelParams, Shading, Vec3};

use super::OFFSCREEN_FORMAT;
use super::affine;
use super::batch::TexKey;
use super::cut::Cut;
use super::debug_view::{self, ViewNote};
use super::linear;
use super::see_through::{Other, Reach};
use super::surface::{Fill, Relief};

/// The opaque, cutout, lit and translucent pipelines' module.
pub(crate) const MESH_WGSL: &str = concat!(
    include_str!("shaders_tnl.wgsl"),
    include_str!("cut.wgsl"),
    include_str!("layers.wgsl"),
    include_str!("shaders_tnl_lit.wgsl")
);

/// The water pipelines' module: the vertex stage, the per-pixel water the
/// screen-space pass shares (`water.wgsl`) and its entry points.
pub(crate) const MESH_WATER_WGSL: &str = concat!(
    include_str!("shaders_tnl.wgsl"),
    include_str!("cut.wgsl"),
    include_str!("layers.wgsl"),
    include_str!("water.wgsl"),
    include_str!("shaders_tnl_water.wgsl")
);

/// A mesh vertex as the vertex stage reads it (`MeshIn`): one per triangle
/// corner, so a corner carries its triangle's face normal (flat shading).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MeshVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    /// The triangle's model-space `(p1 - p0) × (p2 - p0)`.
    pub face: [f32; 3],
    pub color: [u8; 4],
    pub uv: [f32; 2],
    /// Joint, second joint (`SKW2`, `SKW4`), color slot, third joint
    /// (`SKW4`). On a still mesh with `RLFW` the fourth is `MARCH_MARK`
    /// and `skin2[1]` 255 minus the vertex's march weight.
    pub skin: [u8; 4],
    /// Fourth joint (`SKW4`), then the second, third and fourth joints'
    /// weights in 1/255 (`SKW2`: only the second; 0 = the first joint only).
    /// A still mesh's first is its flutter mask (`FLUT`) plus one, 0 without.
    pub skin2: [u8; 4],
}

/// One drawn copy (`InstIn`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuInstance {
    /// The model matrix's rows (normals, face normals, joints).
    pub model: [[f32; 4]; 3],
    /// `view · model`, multiplied on the CPU like the CPU path does.
    pub model_view: [[f32; 4]; 3],
    /// Tint, emissive (RGB8, its strength in the fourth byte), flags, the
    /// detail layer's UV scale (f32 bits, a power of two or 0) with the
    /// texture scroll's u in the low 16 bits ([`scrolled_instance`]).
    pub misc: [u32; 4],
    /// The palette's colors (white without one). Their alpha is unused by
    /// the palette: the first one's is the draw's metal, the next two hold
    /// the scroll's v (high byte, low byte), the last the first alpha a
    /// cutout draw keeps ([`cutoff_instance`]).
    pub palette: [u32; 4],
}

/// `MeshCtx` in the shader: what a [`TnlContext`] derives from the camera,
/// the light and the screen.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct MeshCtx {
    proj: [f32; 4],
    sun: [f32; 4],
    sun_color: [f32; 4],
    ambient: [f32; 4],
    fog_color: [f32; 4],
    fog_range: [f32; 4],
    view_up: [f32; 4],
    /// The two-color ambient's ground (the sky's color without one); w: 1
    /// when the light has a ground or a rim (`Light::has_terms`).
    ground: [f32; 4],
    /// The rim's color × strength; w: 1 when it is on.
    rim: [f32; 4],
    /// The camera's world position (the rim's view direction).
    eye: [f32; 4],
    /// The world's x and z axes in view space, beside `view_up`: what a
    /// swayed vertex moves along. (For kept plants, the three's `w` is the
    /// eye they are thinned from.)
    view_x: [f32; 4],
    view_z: [f32; 4],
    /// The wind ([`trino_core::wind::WindFrame::rows`]), zero without one.
    wind: [[f32; 4]; 3],
    /// `view · (0, 0, 0)`; w: 1 for kept plants ([`GpuTnl::push_plants`]), whose
    /// instances hold no model-view matrix.
    origin: [f32; 4],
    /// Kept plants' thinning (`FoliageView`): near, far, thin, density.
    thin: [f32; 4],
}

/// Joint matrices of one draw: up to 128 joints × 3 rows (`Joints`, issue
/// #178). The binding window is that big; a draw writes only its own
/// joints' rows, and the next block starts at the next uniform offset
/// alignment, so a 26-joint rig costs less to upload than it did.
const JOINT_ROWS: usize = 3 * trino_core::render3d::MAX_JOINTS_WIDE;
type JointBlock = [[f32; 4]; JOINT_ROWS];
/// Bytes of the binding window.
const JOINT_BLOCK_BYTES: u64 = (JOINT_ROWS * 16) as u64;

const SHADING_FLAT: u32 = 1;
const SHADING_UNLIT: u32 = 2;
const FLAG_AFFINE: u32 = 4;
const FLAG_SKINNED: u32 = 8;
/// Four weights per vertex (`SKW4`): the vertex stage sums four joints.
const FLAG_WEIGHTS4: u32 = 32;
/// Shaded per pixel (the lit pipelines); bits 8..16 the gloss, 16..19 the
/// light set, 19..27 the light mask, 28..30 the set's two high bits; the linear
/// tier's 27 receives the sun's map.
const FLAG_LIT: u32 = 16;
/// The vertex colors weigh the draw's surface layers and tint nothing
/// ([`painted_instance`]).
const FLAG_PAINTED: u32 = 64;
/// The draw is a decal (`trino_core::surface::decal_z`).
const FLAG_DECAL: u32 = 128;
/// A painted draw's alpha is no opacity ([`whole_instance`]).
const FLAG_WHOLE: u32 = 1 << 30;

/// The draw rides its liquid's swell ([`swelling_instance`]).
const FLAG_SWELL: u32 = 1 << 31;

// `GpuInstance::misc[3]`, the word of what else a copy does. Its layout is
// here and in `shaders_tnl.wgsl`, and nobody else takes a bit of it:
//   0..15   the texture scroll's u ([`scrolled_instance`])
//   16..18  the three flags below
//   19..22  and 31: the share of a change of level ([`cutoff_instance`])
//   23..26  the detail layer's UV scale ([`detail_bits`])
//   27..30  the sway ([`swaying_instance`])

/// The normals go along the inverse transpose, the copy's triangles are
/// wound the other way (a mirroring matrix, or the back faces alone;
/// `affine.rs`), and a multiply draw fades to white in the fog.
const FLAG_SKEWED: u32 = 1 << 16;
const FLAG_REWOUND: u32 = 1 << 17;
const FLAG_MULTIPLY: u32 = 1 << 18;
const SHARE_SHIFT: u32 = 19;
const SHARE_HIGH_SHIFT: u32 = 31;
const DETAIL_SHIFT: u32 = 23;
const SWAY_SHIFT: u32 = 27;
const SWAY_MASK: u32 = 15 << SWAY_SHIFT;

/// What a per-pixel lit draw adds to its instance: the light set it reads
/// (`lights::LightSets::index`, 0..29, or the linear tier's `Slot::set`,
/// 0..20), the lights that reach it (one bit
/// per local light) and its gloss (0..=255, `ModelParams::gloss`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LitDraw {
    pub set: u32,
    pub mask: u32,
    pub gloss: u8,
    /// Under the sun's map (the linear tier, `linear.wgsl`).
    pub receives: bool,
}

impl LitDraw {
    fn flags(self) -> u32 {
        FLAG_LIT
            | (self.gloss as u32) << 8
            | (self.set & 7) << 16
            | (self.mask & 255) << 19
            | (self.receives as u32) << 27
            | (self.set >> 3 & 3) << 28
    }
}

/// [`MeshVertex::skin`]'s fourth byte where its `skin2` has the march's
/// weight and no joint's.
pub(crate) const MARCH_MARK: u8 = 255;

const MESH_VERTEX_STRIDE: u64 = core::mem::size_of::<MeshVertex>() as u64;
const INSTANCE_STRIDE: u64 = core::mem::size_of::<GpuInstance>() as u64;

fn pack(c: Color) -> u32 {
    u32::from_le_bytes([c.r, c.g, c.b, c.a])
}

/// `at` in `skin` and `skin2` as `surf_under_mesh` reads it: 12.12 with a
/// sign, so ±2048 repeats. The color slot (`skin[2]`) and the flutter
/// (`skin2[0]`) stay 0: every other pipeline reads a plain still vertex.
fn under_bytes(at: trino_core::Vec2) -> ([u8; 4], [u8; 4]) {
    const MOST: f32 = 2047.999;
    let fixed = |v: f32| {
        let v = v.clamp(-MOST, MOST) * 4096.0;
        (v + 0.5).floor() as i32
    };
    let [a, b, c, _] = fixed(at.x).to_le_bytes();
    let [d, e, f, _] = fixed(at.y).to_le_bytes();
    ([a, b, 0, c], [0, d, e, f])
}

/// The vertex stream of `mesh` for the GPU path: three vertices per
/// triangle, in index order.
pub fn mesh_vertices(mesh: &Mesh) -> Vec<MeshVertex> {
    let tris = mesh.index_count / 3;
    let mut out = Vec::with_capacity(tris * 3);
    let textured = mesh.has_uvs();
    let skinned = mesh.joint_count() != 0;
    for t in 0..tris {
        let idx = [0, 1, 2].map(|k| mesh.index(t * 3 + k) as usize);
        let p = idx.map(|i| mesh.position(i));
        let face = (p[1] - p[0]).cross(p[2] - p[0]);
        for (k, &i) in idx.iter().enumerate() {
            let n = mesh.normal(i);
            let c = mesh.color(i);
            let uv = if textured {
                mesh.uv(i)
            } else {
                trino_core::Vec2::ZERO
            };
            let joint = if skinned { mesh.joint_of_vertex(i) } else { 0 } as u8;
            // Four weights: the three extra joints and their bytes; two:
            // the second joint and its byte; else the first joint alone.
            // A vertex that does not skin has its flutter mask where the
            // second skin has nothing: 0 none, else the mask plus one.
            let leaf = || mesh.flutter(i).map_or(0, |f| f.min(254) + 1);
            let (skin, skin2) = if !skinned && let Some(under) = mesh.uv2(i) {
                // A decal over a marched surface: that surface's coordinate
                // where a still mesh has no joint (`surf_under_mesh`).
                under_bytes(under)
            } else if !skinned && mesh.has_march_weights() {
                // A still mesh with `relief_edges`: what the march leaves
                // out here, behind a joint no skeleton has (the march's
                // vertex stage reads it, `surface.rs`; no other does).
                (
                    [0, 0, mesh.slot(i), MARCH_MARK],
                    [leaf(), 255 - mesh.march_weight(i), 0, 0],
                )
            } else if let Some([j1, j2, j3, w1, w2, w3]) = mesh.wide_raw(i) {
                ([joint, j1, mesh.slot(i), j2], [j3, w1, w2, w3])
            } else if let Some([j1, w1]) = mesh.blend_raw(i).filter(|b| b[1] != 0) {
                ([joint, j1, mesh.slot(i), 0], [0, w1, 0, 0])
            } else {
                ([joint, joint, mesh.slot(i), 0], [leaf(), 0, 0, 0])
            };
            out.push(MeshVertex {
                pos: [p[k].x, p[k].y, p[k].z],
                normal: [n.x, n.y, n.z],
                face: [face.x, face.y, face.z],
                color: [c.r, c.g, c.b, c.a],
                uv: [uv.x, uv.y],
                skin,
                skin2,
            });
        }
    }
    out
}

/// Vertices written to the upload memory at a time
/// ([`GpuTnl::write_dynamic`]): they fit the L1 cache.
const UPLOAD_CHUNK: usize = 192;

/// Vertex `d` of a dynamic mesh as [`mesh_vertices`] gives it of the same
/// mesh baked: no joints, no slots, and UVs only when it has them.
#[inline]
fn dynamic_vertex(d: &trino_core::DynVertex, uvs: bool, face: [f32; 3]) -> MeshVertex {
    let (p, n, c) = (d.position, d.normal, d.color);
    MeshVertex {
        pos: [p.x, p.y, p.z],
        normal: [n.x, n.y, n.z],
        face,
        color: [c.r, c.g, c.b, c.a],
        uv: if uvs { [d.uv.x, d.uv.y] } else { [0.0; 2] },
        skin: [0; 4],
        skin2: [0; 4],
    }
}

/// Triangle `t` of a dynamic mesh, with its own face normal. Written in
/// place, by a loop: `array::map` here compiled to a call per corner, and the
/// stream took longer than the blob it replaced.
#[inline]
fn dynamic_corners(mesh: &DynamicMesh<'_>, t: &[u16; 3], out: &mut [MeshVertex; 3]) {
    let v = mesh.vertices;
    let [a, b, c] = [&v[t[0] as usize], &v[t[1] as usize], &v[t[2] as usize]];
    let face = (b.position - a.position).cross(c.position - a.position);
    for (d, o) in [a, b, c].into_iter().zip(out) {
        *o = dynamic_vertex(d, mesh.uvs, [face.x, face.y, face.z]);
    }
}

/// Whether a dynamic mesh goes to the GPU with each vertex once and its
/// indices, rather than three vertices a triangle. Not where the draw reads
/// the triangle's own normal (`face`: flat shading, a decal's slope), which a
/// shared vertex can't hold; nor with a vertex 65 535, which WebGL2 always
/// reads as the end of a strip (`PRIMITIVE_RESTART_FIXED_INDEX`); nor where
/// it is no smaller.
fn shares_vertices(vertices: usize, indices: usize, params: &ModelParams) -> bool {
    let face = params.shading == Shading::Flat || params.flags.decal();
    let vertex = MESH_VERTEX_STRIDE as usize;
    !face && vertices <= 0xFFFF && vertices * vertex + indices * 2 < indices * vertex
}

/// The size of a new buffer for a dynamic stream of `need` bytes.
fn buffer_size(need: u64, exact: bool) -> u64 {
    if exact {
        need
    } else {
        need.next_power_of_two().max(4096)
    }
}

/// (A write is whole words: an odd count has one index of padding.)
fn index_bytes(corners: usize) -> u64 {
    (corners as u64 * 2).next_multiple_of(4)
}

/// What the buffers of a kept mesh's stream take once it is written, over
/// those (`vertices`, `indices`) it has.
fn stream_room(mesh: &DynamicMesh<'_>, shared: bool, have: Option<(u64, Option<u64>)>) -> u64 {
    let corners = mesh.indices.len();
    let count = if shared { mesh.vertices.len() } else { corners };
    let one = |have: Option<u64>, need: u64, exact| {
        have.filter(|&h| h >= need)
            .unwrap_or_else(|| buffer_size(need, exact))
    };
    let exact = have.is_none();
    let vertices = one(have.map(|h| h.0), count as u64 * MESH_VERTEX_STRIDE, exact);
    let indices = have.and_then(|h| h.1);
    vertices
        + if shared {
            one(indices, index_bytes(corners), exact)
        } else {
            indices.unwrap_or(0)
        }
}

/// The copy of a draw ([`GpuInstance`]): matrices, surface and flags.
/// `affine`: the CPU path interpolates this draw's colors affinely (no
/// depth splits: untextured and unfogged, `split_policy` false).
pub fn instance(
    ctx: &TnlContext,
    mesh: &Mesh,
    model: &Mat34,
    params: &ModelParams,
    affine: bool,
    detail_scale: f32,
    lit: Option<LitDraw>,
) -> GpuInstance {
    let (view, _, _) = ctx.projection();
    let mv = view.mul(model);
    let shading = match params.shading {
        Shading::Gouraud => 0,
        Shading::Flat => SHADING_FLAT,
        Shading::Unlit => SHADING_UNLIT,
    };
    let flags = shading
        | if affine { FLAG_AFFINE } else { 0 }
        | if mesh.joint_count() != 0 {
            FLAG_SKINNED
        } else {
            0
        }
        | if mesh.has_wide_skin() {
            FLAG_WEIGHTS4
        } else {
            0
        }
        | if params.flags.decal() && params.water.is_none() {
            FLAG_DECAL
        } else {
            0
        }
        | lit.map_or(0, LitDraw::flags);
    let mut palette = match params.palette {
        Some(p) if mesh.has_slots() => p.map(pack),
        _ => [pack(Color::WHITE); 4],
    };
    palette[0] = palette[0] & 0x00FF_FFFF | (params.metal as u32) << 24;
    GpuInstance {
        model: model.m,
        model_view: mv.m,
        misc: [
            pack(params.tint),
            pack(Color {
                a: params.emissive_strength.0,
                ..params.emissive
            }),
            flags,
            detail_bits(detail_scale),
        ],
        palette,
    }
}

/// The detail layer's UV scale ([`trino_core::DetailTexture::scale`]: a power
/// of two, 0 none) in its four bits: 0, or `k` for 2^(k-1).
fn detail_bits(scale: f32) -> u32 {
    let whole = scale as u32;
    debug_assert!(
        scale == 0.0 || (whole.is_power_of_two() && whole as f32 == scale && whole <= 1 << 14),
        "a detail scale of {scale}"
    );
    whole.checked_ilog2().map_or(0, |k| (k + 1) << DETAIL_SHIFT)
}

/// The copy of a draw whose texture has scrolled by `offset`
/// (`trino_core::UvScroll::offset`, 1/65536 of a repeat).
pub fn scrolled_instance(mut inst: GpuInstance, offset: [u16; 2]) -> GpuInstance {
    let [u, v] = offset.map(u32::from);
    inst.misc[3] = inst.misc[3] & !0xFFFF | u;
    inst.palette[1] = inst.palette[1] & 0x00FF_FFFF | (v >> 8) << 24;
    inst.palette[2] = inst.palette[2] & 0x00FF_FFFF | (v & 0xFF) << 24;
    inst
}

/// The copy of a palette draw: its tint set, in the low bits of the first
/// color slot (a palette mesh has no slots of its own).
pub fn tinted_instance(mut inst: GpuInstance, set: u8) -> GpuInstance {
    inst.palette[0] = (inst.palette[0] & !31) | u32::from(set & 31);
    inst
}

/// The copy of a draw that moves with the wind, `steps` of 15
/// (`trino_core::wind::sway_steps`); 0 leaves it still.
pub fn swaying_instance(mut inst: GpuInstance, steps: u8) -> GpuInstance {
    inst.misc[3] |= (steps as u32) << SWAY_SHIFT & SWAY_MASK;
    inst
}

/// The copy of a multiply draw (`Blend::Multiply`, ADR 0085): the fog fades
/// its alpha instead of tinting it. (The linear tier fogs per pixel.)
pub fn multiply_instance(mut inst: GpuInstance) -> GpuInstance {
    inst.misc[3] |= FLAG_MULTIPLY;
    inst
}

/// The copy of a cutout draw: the first alpha it keeps
/// (`Renderer::set_alpha_cutoff`, ADR 0085) in the top byte the last palette
/// entry leaves free, and its share of a change of detail (ADR 0132) in
/// `misc[3]`, four bits and the sign.
pub fn cutoff_instance(mut inst: GpuInstance, cut: Cut) -> GpuInstance {
    inst.palette[3] = (inst.palette[3] & 0x00FF_FFFF) | (cut.first() as u32) << 24;
    let share = cut.share_bits();
    inst.misc[3] |= (share & 15) << SHARE_SHIFT | (share >> 4) << SHARE_HIGH_SHIFT;
    inst
}

/// The copy of a draw with what its matrix and pose do to it.
fn shaped_instance(mut inst: GpuInstance, shape: affine::Shape) -> GpuInstance {
    if shape.skewed {
        inst.misc[3] |= FLAG_SKEWED;
    }
    if shape.mirrored {
        inst.misc[3] |= FLAG_REWOUND;
    }
    inst
}

/// A water draw's copy: [`instance`] naming its water set (`water.rs`,
/// 0..8) in the bits a lit draw uses for its light set.
pub fn water_instance(mut inst: GpuInstance, set: u32) -> GpuInstance {
    inst.misc[2] = (inst.misc[2] & !(7 << 16)) | (set & 7) << 16;
    inst
}

/// The copy of a draw whose vertex colors are the weights of its layers
/// (`SurfaceLayers::vertex_weights`), when `painted`.
pub fn painted_instance(mut inst: GpuInstance, painted: bool) -> GpuInstance {
    if painted {
        inst.misc[2] |= FLAG_PAINTED;
    }
    inst
}

/// The copy of a painted draw whose vertex alpha is no opacity (a liquid's
/// border, `trino_core::LiquidVertex`).
pub fn whole_instance(mut inst: GpuInstance, whole: bool) -> GpuInstance {
    if whole {
        inst.misc[2] |= FLAG_WHOLE;
    }
    inst
}

/// The copy of a liquid whose vertices ride its swell
/// (`trino_core::Liquid::lift`).
pub fn swelling_instance(mut inst: GpuInstance, swells: bool) -> GpuInstance {
    if swells {
        inst.misc[2] |= FLAG_SWELL;
    }
    inst
}

/// The light, fog and projection of `ctx` as the shader reads them.
fn mesh_ctx(ctx: &TnlContext) -> MeshCtx {
    let (view, focal, screen) = ctx.projection();
    let light = ctx.light();
    let ldir = light.dir.normalized();
    let f = |c: Color| [c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0];
    let (lc, ac) = (f(light.color), f(light.ambient_color));
    let white = light.color == Color::WHITE && light.ambient_color == Color::WHITE;
    let fog = light.fog;
    MeshCtx {
        proj: [
            2.0 * focal / screen.x,
            2.0 * focal / screen.y,
            ctx.near(),
            focal,
        ],
        sun: [ldir.x, ldir.y, ldir.z, light.ambient],
        sun_color: [lc[0], lc[1], lc[2], white as u32 as f32],
        ambient: [ac[0], ac[1], ac[2], 0.0],
        fog_color: [
            fog.color.r as f32,
            fog.color.g as f32,
            fog.color.b as f32,
            fog.enabled() as u32 as f32,
        ],
        fog_range: [fog.near, fog.far, 0.0, 0.0],
        view_up: [view.m[0][1], view.m[1][1], view.m[2][1], 0.0],
        ground: {
            let g = light.ground.map_or(ac, f);
            [g[0], g[1], g[2], light.has_terms() as u32 as f32]
        },
        rim: {
            let (r, k) = (f(light.rim.color), light.rim.strength);
            let on = light.has_terms() && k > 0.0;
            [r[0] * k, r[1] * k, r[2] * k, on as u32 as f32]
        },
        eye: {
            let e = ctx.camera().eye;
            [e.x, e.y, e.z, 0.0]
        },
        view_x: [view.m[0][0], view.m[1][0], view.m[2][0], 0.0],
        view_z: [view.m[0][2], view.m[1][2], view.m[2][2], 0.0],
        // (The frame's, set by `draw`.)
        wind: [[0.0; 4]; 3],
        origin: [view.m[0][3], view.m[1][3], view.m[2][3], 0.0],
        thin: [0.0; 4],
    }
}

/// How one plant was drawn ([`GpuTnl::take_probe`]): the draw, and what its
/// instance says that every kept plant says too.
pub(super) struct Probe {
    draw: GpuDraw,
    words: PlantWords,
}

impl Probe {
    pub fn words(&self) -> PlantWords {
        self.words
    }
}

/// What every instance of a kept run says alike: `misc[2]`, `misc[3]` and the
/// palette.
pub(super) type PlantWords = (u32, u32, [u32; 4]);

/// One patch's plants of one species, written once and drawn from.
struct PlantBuf {
    buf: wgpu::Buffer,
    /// The last frame that drew it.
    used: u64,
}

/// Frames a patch's buffer stays once nothing draws it.
const KEPT_FRAMES: u64 = 240;

/// A resident mesh: its vertex stream on the GPU.
struct GpuMesh {
    buf: wgpu::Buffer,
    /// Per-corner toon attributes (`TOON` section, slot 2); `None` for meshes
    /// without a `TOON` section (those bind `GpuTnl::default_toon_buf`).
    toon_buf: Option<wgpu::Buffer>,
    /// Per-corner palette stream (`palette::SurfVertex`, slot 2); `None` for
    /// meshes without a `SURF` section.
    surf_buf: Option<wgpu::Buffer>,
    /// Corners it draws: vertices of `buf`, or indices of `indices`.
    verts: u32,
    /// A dynamic mesh's stream with each vertex once
    /// ([`GpuTnl::write_dynamic`]); the buffer stays for the next frame when
    /// one is written whole.
    indices: Option<wgpu::Buffer>,
    indexed: bool,
    /// What the stream takes of its buffers.
    bytes: u64,
    /// The writing of a kept mesh it holds ([`GpuTnl::keep_dynamic`]); 0: not
    /// one's, or not whole.
    rev: u64,
    /// What a kept mesh's buffers take, their spare room too; 0: not one's.
    held: u64,
}

/// What became of a kept mesh's draw ([`GpuTnl::keep_dynamic`]).
pub enum Kept {
    /// It has its stream, for which so many bytes were sent.
    Sent(u64),
    /// Its stream had to be written, and the mesh can't be read.
    Invalid,
    /// Its stream had to be written, and there is no room for it.
    Full,
}

/// The streams of a kept mesh, by what its draws need of them
/// ([`shares_vertices`]; indices are wound as they are drawn). 0 is never
/// one: the draw is recorded under it, and then given its own.
const KEPT_SHARED: u8 = 1;
const KEPT_SHARED_MIRRORED: u8 = 2;
const KEPT_CORNERS: u8 = 3;
const KEPT_SLOTS: [u8; 3] = [KEPT_SHARED, KEPT_SHARED_MIRRORED, KEPT_CORNERS];

/// Which of a batch's passes a draw belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MeshPass {
    /// Depth-tested and written, in any order (ahead of the CPU path's
    /// triangles).
    Opaque,
    /// Blended, depth-tested, never written: after the batch's opaque
    /// triangles and shadows, back to front with the CPU path's blended
    /// triangles ([`trino_core::render3d::pc_translucent`]).
    Blend,
    /// Added to the frame (`Blend::Add`), depth-tested, never written:
    /// sorted in [`MeshPass::Blend`]'s stream.
    Add,
    /// Multiplies the frame (`Blend::Multiply`, ADR 0085), depth-tested,
    /// never written: sorted in [`MeshPass::Blend`]'s stream.
    Multiply,
    /// A water surface: displaced here, shaded per pixel, blended last.
    Water,
}

impl MeshPass {
    /// Passes in all.
    pub const COUNT: usize = 5;

    /// The pass of a draw that isn't water: additive or multiply whatever
    /// its alpha, else blended or opaque by
    /// [`trino_core::render3d::pc_translucent`].
    pub fn of(mesh: &Mesh, params: &ModelParams) -> MeshPass {
        match params.blend {
            trino_core::Blend::Add => MeshPass::Add,
            trino_core::Blend::Multiply => MeshPass::Multiply,
            trino_core::Blend::Alpha => {
                if trino_core::render3d::pc_translucent(mesh, params) {
                    MeshPass::Blend
                } else {
                    MeshPass::Opaque
                }
            }
        }
    }
}

/// `mesh`'s sphere placed by `matrix`; without one, all there is.
pub fn placed_sphere(mesh: &Mesh, matrix: &Mat34) -> (Vec3, f32) {
    let Some((c, r)) = mesh.bounds() else {
        return (Vec3::ZERO, f32::INFINITY);
    };
    let s = matrix.axis_scales_sq();
    let reach = if matrix.is_orthogonal() {
        s.x.max(s.y).max(s.z)
    } else {
        s.x + s.y + s.z
    };
    (matrix.transform_point(c), r * reach.sqrt())
}

/// A draw's [`ModelParams::order`] from 0 up, as the sort keys hold it.
pub fn order_rank(params: &ModelParams) -> u8 {
    (params.order() - trino_core::DrawFlags::ORDER_MIN) as u8
}

/// The streams a model of `layout` is resident as ([`mesh_key`]'s slots).
pub fn slots(layout: &trino_core::MeshLayout) -> std::ops::RangeInclusive<u8> {
    match layout.submesh_count() {
        0 => 0..=0,
        n => 1..=n as u8,
    }
}

/// The bytes `mesh`'s stream takes on the GPU.
pub fn stream_bytes(mesh: &Mesh) -> u32 {
    mesh.index_count as u32 * MESH_VERTEX_STRIDE as u32
}

/// The band of distance an opaque draw is sorted by: its depth's octave (8
/// to 16 m, 16 to 32 m, ..), so a world drawn at a reduced scale has as many.
/// Sorting by the depth itself would break the runs that share an instanced
/// call; a scene has a handful of octaves.
fn band(depth: f32) -> u32 {
    depth.max(0.0).to_bits() >> 23
}

/// What opaque draws go by before their state: the game's order, the solid
/// before those with holes (which can't be told hidden before they are
/// shaded), near before far. `bands`: `PcRenderer::set_opaque_bands`.
fn opaque_rank(order: u8, cutout: bool, depth: f32, bands: bool) -> (u8, bool, u32) {
    if bands {
        (order, cutout, band(depth))
    } else {
        (0, cutout, 0)
    }
}

/// The key of a resident mesh stream: the model's handle and the submesh it
/// holds, as [`trino_core::MeshLayout::submesh_slot`] gives it (0: the whole
/// mesh). A model with submeshes keeps one stream per submesh, so a draw of
/// one uploads and draws only its own triangles.
pub fn mesh_key(model: u32, slot: u8) -> u64 {
    (model as u64) << 8 | slot as u64
}

/// A recorded draw of the current batch: `count` instances from `first`
/// in the batch's instance list. Sorted draws (all but the opaque) hold one copy
/// each, with the view depth they sort by.
#[derive(Clone, Copy, Debug)]
struct GpuDraw {
    model: u64,
    ctx: u32,
    joints: u32,
    texture: Option<TexKey>,
    /// A painted instance's surface stream ([`GpuTnl::paint_stream`]).
    paint: u32,
    double_sided: bool,
    lit: bool,
    toon: bool,
    outline: bool,
    linear: Option<u8>,
    cutout: bool,
    /// Its triangles are wound the other way (`affine::Shape::mirrored`).
    mirrored: bool,
    pass: MeshPass,
    /// Its place among the sorted draws, before the depth (`order_rank`).
    order: u8,
    depth: f32,
    /// A sorted copy's sphere in the view.
    center: Vec3,
    radius: f32,
    first: u32,
    count: u32,
    /// The CPU path draws it (`see_through::Both`).
    dropped: bool,
    /// `count` instances of these kept plants instead of the frame's.
    kept: Option<u64>,
    /// Every copy is past its march's end ([`march_past`]).
    past: bool,
}

impl GpuDraw {
    /// Whether two draws can share one instanced call (same pipeline set,
    /// texture, mesh, context and pose).
    fn joins(&self, o: &GpuDraw) -> bool {
        self.model == o.model
            && self.ctx == o.ctx
            && self.joints == o.joints
            && self.texture == o.texture
            && self.paint == o.paint
            && self.double_sided == o.double_sided
            && self.lit == o.lit
            && self.toon == o.toon
            && self.outline == o.outline
            && self.linear == o.linear
            && self.cutout == o.cutout
            && self.mirrored == o.mirrored
            && self.pass == o.pass
            && self.kept.is_none()
            && o.kept.is_none()
    }
}

/// One instanced draw call of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuBatch {
    model: u64,
    /// The surface stream a palette draw takes in place of its mesh's
    /// (0: the mesh's).
    paint: u32,
    ctx: u32,
    joints: u32,
    pub texture: Option<TexKey>,
    /// Its pipeline in a [`pipelines`] set ([`pipe_index`]).
    pipe: u8,
    /// The lit pipelines (the light sets bound).
    pub lit: bool,
    /// The toon ramp pipelines (`toon.rs`, issue #400).
    pub toon: bool,
    /// The toon inverted-hull outline pipeline (`toon.rs`, issue #400).
    pub outline: bool,
    /// The linear tier's pipelines instead, and this block of its sets
    /// (`linear.rs`).
    pub linear: Option<u8>,
    /// The cutout pipelines.
    pub cutout: bool,
    /// Drawn with each triangle's corners in the other order.
    mirrored: bool,
    pub pass: MeshPass,
    pub instances: Range<u32>,
    /// Its instances are these kept plants', not the frame's.
    kept: Option<u64>,
    /// Every copy is past its march's end: the call takes the pipeline
    /// without the parallax.
    past: bool,
}

/// What a draw needs besides its instance: the mesh, the joints of its pose
/// (none for a static mesh), its texture and whether back faces show.
pub struct DrawKey<'a> {
    /// The resident mesh's [`mesh_key`].
    pub model: u64,
    pub mesh: &'a Mesh<'a>,
    pub params: &'a ModelParams,
    pub texture: Option<TexKey>,
    /// A painted instance's surfaces ([`GpuTnl::paint_stream`]), 0 for the
    /// mesh's own.
    pub paint: u32,
    /// Shaded per pixel: every instance carries a [`LitDraw`].
    pub lit: bool,
    /// Shaded with a toon ramp (`toon.rs`; `lit` is also true).
    pub toon: bool,
    /// Drawn as a toon inverted-hull outline (`toon.rs`, back faces only).
    pub outline: bool,
    /// Shaded by the linear tier (`lit` too: its set is one of this block).
    pub linear: Option<u8>,
    /// The texture's alpha is a mask: cut where the instance says
    /// ([`cutoff_instance`]).
    pub cutout: bool,
    /// Only the back faces (`Renderer::set_back_faces`, ADR 0085).
    pub back_faces: bool,
    /// Opaque, translucent, additive or multiply (every copy sorted on its
    /// own) or water (the instance names its set, [`water_instance`]).
    pub pass: MeshPass,
    /// What it says of itself for the frame's debug view; `None` without
    /// one (`debug_view.rs`).
    pub view: Option<ViewNote>,
    /// Metres from the eye past which a marched surface's march does nothing
    /// ([`march_past`]); infinite for a draw that marches wherever it is, or
    /// not at all.
    pub march_end: f32,
}

/// Whether nothing of `mesh` placed by `inst` is nearer the eye than `end`,
/// past which a parallax's fade has taken the whole march (ADR 0122): its
/// pixels are those of the pipeline without one. A mesh that leaves its
/// sphere (posed, swelling or swaying) is taken for near.
fn march_past(ctx: &TnlContext, mesh: &Mesh, inst: &GpuInstance, joints: u32, end: f32) -> bool {
    let moves = inst.misc[2] & FLAG_SWELL != 0 || inst.misc[3] & SWAY_MASK != 0;
    if !end.is_finite() || joints != 0 || moves {
        return false;
    }
    let (center, radius) = placed_sphere(mesh, &Mat34 { m: inst.model });
    let from = center - ctx.camera().eye;
    // (A margin over what the shader rounds away.)
    from.dot(from).sqrt() - radius >= end * 1.001 + 0.01
}

impl GpuBatch {
    /// The relief of the pipeline the call takes, its surface's being
    /// `relief`: none past the march's end. (A surface that writes depth
    /// keeps its own.)
    fn relief(&self, relief: Relief) -> Relief {
        match (self.past, relief) {
            (true, Relief::March | Relief::Plain) => Relief::Flat,
            _ => relief,
        }
    }
}

/// The GPU T&L path's pipelines, resident meshes and per-frame streams.
pub struct GpuTnl {
    bgl: wgpu::BindGroupLayout,
    /// The opaque, translucent, water and additive pipelines ([`pipe_index`]);
    /// single- and (built on demand) multisampled ([`pipelines`]).
    pipelines: Family<MESH_PIPES>,
    ms_pipelines: Option<Family<MESH_PIPES>>,
    /// The same into the post stack's HDR target (issue #64): single
    /// sampled, then multisampled; built when post first runs.
    hdr_pipelines: [Option<Family<MESH_PIPES>>; 2],
    meshes: HashMap<u64, GpuMesh>,
    /// The sum of their [`GpuMesh::held`].
    kept_bytes: u64,
    /// The frame's runs that left their march out ([`march_past`]).
    pub marches_cut: u32,
    /// See [`GpuTnl::sweeps`].
    sweeps: u64,
    /// Vertex buffers created for meshes so far (uploads, and a dynamic
    /// mesh growing past its buffer): a mesh rewritten every frame in
    /// place adds none.
    buffers_created: u64,
    /// Opaque draws go near to far ([`band`]); a test compares without.
    pub bands: bool,
    /// Bytes between two context blocks (the device's uniform offset
    /// alignment), and the alignment of a joint block's start.
    ctx_stride: u64,
    joint_align: u64,
    ctx_buf: wgpu::Buffer,
    joint_buf: wgpu::Buffer,
    inst_buf: wgpu::Buffer,
    /// The corners of any mesh's stream with every triangle wound the other
    /// way (0 2 1, 3 5 4, ..), for the mirrored draws; made for the first.
    rewound: Option<wgpu::Buffer>,
    /// Shared fallback slot-2 toon buffer filled with `ToonVertex::DEFAULT`
    /// for toon draws of meshes without a `TOON` section (or dynamic meshes);
    /// `None` until first needed.
    default_toon_buf: Option<wgpu::Buffer>,
    /// Painted instances' surface streams (issue #372), by the number a draw
    /// names one by, and the number of each mask's stream over a mesh (with
    /// the mesh's revision).
    paints: HashMap<u32, wgpu::Buffer>,
    paint_of: HashMap<(u32, u64), (u64, u32)>,
    paints_made: u32,
    bg: wgpu::BindGroup,
    /// The frame's contexts (deduplicated against the last one), joint
    /// blocks (0 = identity, for static meshes), instances in draw-call
    /// order and draw calls.
    ctxs: Vec<MeshCtx>,
    last_ctx: Option<MeshCtx>,
    /// The wind the next draws read.
    wind: [[f32; 4]; 3],
    /// The frame's joint blocks, one after another: each starts at the
    /// device's offset alignment and holds its draw's joints' rows (block 0,
    /// at 0, is the identity). [`GpuDraw::joints`] is a block's byte offset.
    joint_rows: Vec<[f32; 4]>,
    /// The last block's byte offset (the buffer reaches a window past it).
    joint_last: u32,
    instances: Vec<GpuInstance>,
    batches: Vec<GpuBatch>,
    /// The plants kept on the GPU, by what they are made of.
    plants: HashMap<u64, PlantBuf>,
    /// Frames begun.
    frame: u64,
    /// The current batch (between two flushes of the renderer's batch).
    pending: Vec<GpuDraw>,
    pending_inst: Vec<GpuInstance>,
    /// The batch's opaque draws are flushed ([`GpuTnl::flush_opaque`]):
    /// its translucent, additive and water ones wait for [`GpuTnl::emit`].
    opaque_done: bool,
    /// The groups 0..2 and WebGL2 flag the pipelines were built with.
    source: MeshSource,
    /// Posing scratch.
    skin: Box<[Mat34; trino_core::render3d::POSE_JOINTS]>,
    /// The last draw's [`DrawKey::view`]: every draw of a frame has one, or
    /// none has.
    view: Option<ViewNote>,
    /// Beside the instances, the `misc` that `vs_view` reads in their place
    /// ([`view_misc`]): empty without a view.
    tags: Vec<[u32; 4]>,
    pending_tags: Vec<[u32; 4]>,
}

/// What a debug view needs to know of a draw call ([`GpuTnl::view_call`]).
pub(super) struct ViewCall {
    /// It writes depth.
    pub opaque: bool,
    pub cutout: bool,
    /// What its textures are.
    pub read: super::debug_view::Read,
    /// Its layers' id (a surface's, when it has maps).
    pub layers: u16,
    pub faces: Faces,
}

fn align(n: u64, to: u64) -> u64 {
    n.div_ceil(to) * to
}

/// The frame's joint rows with only the identity block in them.
fn identity_rows() -> Vec<[f32; 4]> {
    Mat34::IDENTITY.m.to_vec()
}

/// The pipelines of one target ([`pipe_index`]): opaque (plain, lit,
/// whole and cut; back faces culled or double-sided), translucent (plain,
/// lit; front faces, or back faces for a double-sided draw's first pass),
/// water (culled, double-sided), additive (plain, lit; culled, double-sided)
/// and multiply (plain, lit; culled, double-sided).
pub const MESH_PIPES: usize = 22;

/// Which faces a pipeline rasterizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Faces {
    Front,
    /// A double-sided translucent draw's first pass: the far side of a
    /// convex shape, under its near side.
    Back,
    Both,
}

/// The pipeline of a draw call in a [`pipelines`] set.
fn pipe_index(pass: MeshPass, faces: Faces, lit: bool, cutout: bool) -> usize {
    match pass {
        MeshPass::Opaque => {
            cutout as usize * 4 + lit as usize * 2 + (faces == Faces::Both) as usize
        }
        MeshPass::Blend => 8 + lit as usize * 2 + (faces == Faces::Back) as usize,
        MeshPass::Water => 12 + (faces == Faces::Both) as usize,
        MeshPass::Add => 14 + lit as usize * 2 + (faces == Faces::Both) as usize,
        MeshPass::Multiply => 18 + lit as usize * 2 + (faces == Faces::Both) as usize,
    }
}

/// A [`pipe_index`]'s pipeline: pass, faces, lit, cutout.
fn pipe_kind(i: usize) -> (MeshPass, Faces, bool, bool) {
    match i {
        0..8 => (
            MeshPass::Opaque,
            if i & 1 != 0 {
                Faces::Both
            } else {
                Faces::Front
            },
            i & 2 != 0,
            i & 4 != 0,
        ),
        8..12 => (
            MeshPass::Blend,
            if i & 1 != 0 {
                Faces::Back
            } else {
                Faces::Front
            },
            i & 2 != 0,
            false,
        ),
        12..14 => (
            MeshPass::Water,
            if i & 1 != 0 {
                Faces::Both
            } else {
                Faces::Front
            },
            false,
            false,
        ),
        14..18 => (
            MeshPass::Add,
            if i & 1 != 0 {
                Faces::Both
            } else {
                Faces::Front
            },
            i >= 16,
            false,
        ),
        _ => (
            MeshPass::Multiply,
            if i & 1 != 0 {
                Faces::Both
            } else {
                Faces::Front
            },
            i >= 20,
            false,
        ),
    }
}

/// What building the pipelines takes ([`pipelines`]): the plain and the lit
/// layouts and the shader, and for the water pipelines (whose group 3, the
/// water sets and the scene's depth, depends on the sample count) the
/// first three groups and whether the device is WebGL2.
#[derive(Clone)]
pub struct MeshSource {
    pub layout: wgpu::PipelineLayout,
    pub lit_layout: wgpu::PipelineLayout,
    pub shader: wgpu::ShaderModule,
    pub groups: [wgpu::BindGroupLayout; 3],
    pub webgl2: bool,
}

/// Group 2's layout: the draw's context and joints, at dynamic offsets.
pub(super) fn tnl_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let dynamic = |binding: u32, size: u64| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    };
    let ctx_size = core::mem::size_of::<MeshCtx>() as u64;
    let joint_size = core::mem::size_of::<JointBlock>() as u64;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-tnl-bgl"),
        entries: &[dynamic(0, ctx_size), dynamic(1, joint_size)],
    })
}

impl MeshSource {
    /// `groups`: the globals and the 3D texture layouts (groups 0 and 1,
    /// shared with the screen-space triangle pipelines) and the light sets'
    /// (the lit pipelines' group 3, the screen-space lit pipeline's 2).
    /// `webgl2`: the water pipelines read the depth copy as a float texture
    /// (`depth_as_float`). Two of the same groups are interchangeable (equal
    /// layouts are one to wgpu): a precompile job may build a path's
    /// pipelines before the path is there.
    pub fn new(
        device: &wgpu::Device,
        groups: [&wgpu::BindGroupLayout; 3],
        webgl2: bool,
    ) -> MeshSource {
        let bgl = tnl_bgl(device);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-tnl-layout"),
            bind_group_layouts: &[Some(groups[0]), Some(groups[1]), Some(&bgl)],
            immediate_size: 0,
        });
        let lit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-tnl-lit-layout"),
            bind_group_layouts: &[
                Some(groups[0]),
                Some(groups[1]),
                Some(&bgl),
                Some(groups[2]),
            ],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders_tnl.wgsl"),
            source: wgpu::ShaderSource::Wgsl(MESH_WGSL.into()),
        });
        MeshSource {
            layout,
            lit_layout,
            shader,
            groups: [groups[0].clone(), groups[1].clone(), bgl],
            webgl2,
        }
    }
}

impl GpuTnl {
    pub fn new(device: &wgpu::Device, src: MeshSource) -> GpuTnl {
        let ctx_size = core::mem::size_of::<MeshCtx>() as u64;
        let joint_size = core::mem::size_of::<JointBlock>() as u64;
        let bgl = src.groups[2].clone();
        let pipelines = pipelines(device, &src, 1, OFFSCREEN_FORMAT);
        let a = device.limits().min_uniform_buffer_offset_alignment as u64;
        let ctx_stride = align(ctx_size, a);
        let ctx_buf = uniform(device, "trino-tnl-ctx", ctx_stride * 16);
        let joint_buf = uniform(device, "trino-tnl-joints", align(joint_size, a) * 4);
        let inst_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-tnl-instances"),
            size: INSTANCE_STRIDE * 256,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = bind_group(device, &bgl, &ctx_buf, &joint_buf);
        GpuTnl {
            bgl,
            pipelines,
            ms_pipelines: None,
            hdr_pipelines: [None, None],
            meshes: HashMap::new(),
            kept_bytes: 0,
            marches_cut: 0,
            sweeps: 0,
            bands: true,
            buffers_created: 0,
            ctx_stride,
            joint_align: a,
            ctx_buf,
            joint_buf,
            inst_buf,
            rewound: None,
            default_toon_buf: None,
            paints: HashMap::new(),
            paint_of: HashMap::new(),
            paints_made: 0,
            bg,
            ctxs: Vec::new(),
            last_ctx: None,
            wind: [[0.0; 4]; 3],
            joint_rows: identity_rows(),
            joint_last: 0,
            instances: Vec::new(),
            plants: HashMap::new(),
            frame: 0,
            batches: Vec::new(),
            pending: Vec::new(),
            pending_inst: Vec::new(),
            opaque_done: false,
            source: src,
            skin: Box::new([Mat34::IDENTITY; trino_core::render3d::POSE_JOINTS]),
            view: None,
            tags: Vec::new(),
            pending_tags: Vec::new(),
        }
    }

    /// The multisampled pipelines (`PcRenderer::set_msaa`).
    pub fn ensure_ms(&mut self, device: &wgpu::Device, samples: u32) {
        if self.ms_pipelines.is_none() {
            self.ms_pipelines = Some(pipelines(
                device,
                &self.ms_source(),
                samples,
                OFFSCREEN_FORMAT,
            ));
        }
    }

    pub fn has_ms(&self) -> bool {
        self.ms_pipelines.is_some()
    }

    /// What a precompile job needs to build the multisampled pipelines on
    /// a worker ([`pipelines`]).
    pub fn ms_source(&self) -> MeshSource {
        self.source.clone()
    }

    /// Multisampled pipelines a precompile job built (kept if already set).
    pub fn install_ms(&mut self, pipes: Family<MESH_PIPES>) {
        family::keep(&mut self.ms_pipelines, pipes);
    }

    /// Take over what a precompile job built into a path of its own.
    pub fn install(&mut self, built: GpuTnl) {
        self.pipelines.adopt(&built.pipelines);
        if let Some(p) = built.ms_pipelines {
            self.install_ms(p);
        }
    }

    /// The single-sampled pipelines (`ms`: the multisampled ones, once
    /// asked for), for a warm-up.
    pub fn family(&self, ms: bool) -> Option<&Family<MESH_PIPES>> {
        if ms {
            self.ms_pipelines.as_ref()
        } else {
            Some(&self.pipelines)
        }
    }

    /// The HDR pipelines (`ms`: multisampled), once asked for.
    pub fn hdr_family(&self, ms: bool) -> Option<&Family<MESH_PIPES>> {
        self.hdr_pipelines[ms as usize].as_ref()
    }

    /// Whether the HDR pipelines (`ms`: multisampled) exist.
    pub fn has_hdr(&self, ms: bool) -> bool {
        self.hdr_pipelines[ms as usize].is_some()
    }

    /// Swap the HDR pipelines with `parked` ones, of the other precision.
    pub fn swap_hdr(&mut self, parked: &mut [Option<Family<MESH_PIPES>>; 2]) {
        std::mem::swap(&mut self.hdr_pipelines, parked);
    }

    /// HDR pipelines (kept if already set).
    pub fn install_hdr(&mut self, ms: bool, pipes: Family<MESH_PIPES>) {
        family::keep(&mut self.hdr_pipelines[ms as usize], pipes);
    }

    /// Upload (or replace) the resident vertex stream of mesh `model`.
    ///
    /// Written through the queue, not mapped at creation: Chromium's WebGPU
    /// on SwiftShader (the CI runner) refused a mapped-at-creation buffer
    /// partway through Solid Eleven's 197 meshes ("createBuffer failed ...
    /// too large for the implementation when mappedAtCreation == true").
    pub fn upload_mesh(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        model: u64,
        mesh: &Mesh,
    ) {
        let verts = mesh_vertices(mesh);
        if verts.is_empty() {
            self.meshes.remove(&model);
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&verts);
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-tnl-mesh"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buf, 0, bytes);
        self.buffers_created += 1;
        let (toon_buf, toon_bytes) = if mesh.has_toon() {
            let tv = super::toon::toon_vertices(mesh);
            let tb: &[u8] = bytemuck::cast_slice(&tv);
            let tbuf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-tnl-toon"),
                size: tb.len() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&tbuf, 0, tb);
            self.buffers_created += 1;
            (Some(tbuf), tb.len() as u64)
        } else {
            (None, 0)
        };
        let (surf_buf, surf_bytes) = if mesh.has_surf() {
            let stream = super::palette::surf_vertices(mesh, None);
            let bytes: &[u8] = bytemuck::cast_slice(&stream);
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-tnl-surf"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buf, 0, bytes);
            self.buffers_created += 1;
            (Some(buf), bytes.len() as u64)
        } else {
            (None, 0)
        };
        self.meshes.insert(
            model,
            GpuMesh {
                buf,
                toon_buf,
                surf_buf,
                verts: verts.len() as u32,
                indices: None,
                indexed: false,
                bytes: bytes.len() as u64 + toon_bytes + surf_bytes,
                rev: 0,
                held: 0,
            },
        );
    }

    /// Rewrite the resident vertex stream `model` with a dynamic mesh's
    /// ([`mesh_vertices`] of the same mesh baked), straight from the game's
    /// vertices into the memory the queue uploads from: each vertex once,
    /// with the mesh's indices, where the draw allows it
    /// ([`shares_vertices`]). Its buffers are reused while the stream fits
    /// and replaced by ones of the next power of two when it doesn't, so a
    /// mesh redrawn every frame creates no buffer in steady state. The queue
    /// writes before the next submit: one content per frame. The mesh passed
    /// [`DynamicMesh::check`], and its draw was recorded ([`GpuTnl::draw`]).
    /// Returns the bytes written.
    pub fn write_dynamic(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        model: u64,
        mesh: &DynamicMesh<'_>,
        params: &ModelParams,
    ) -> u64 {
        // The indices are written wound as this draw needs them (a slot is
        // one draw's): `rewound` holds the order of a stream without any.
        let mirrored = (self.pending.iter().rev())
            .find(|d| d.model == model)
            .is_some_and(|d| d.mirrored);
        self.write_stream(device, queue, model, mesh, params, mirrored)
    }

    /// The stream of the kept mesh `key` for the draw just recorded under
    /// `mesh_key(key, 0)`: the one its last draws like this left, when that
    /// holds its writing `rev`, or written now, if `good` says that the mesh
    /// can be read and it takes no more than `room` bytes.
    pub fn keep_dynamic(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        (key, rev): (u32, u64),
        (mesh, good): (&DynamicMesh<'_>, impl FnOnce() -> bool),
        params: &ModelParams,
        room: u64,
    ) -> Kept {
        let shared = self.shares(mesh.vertices.len(), mesh.indices.len(), params);
        let recorded = mesh_key(key, 0);
        let last = self.pending.last().filter(|d| d.model == recorded);
        let Some(mirrored) = last.map(|d| d.mirrored) else {
            return Kept::Sent(0);
        };
        let at = mesh_key(
            key,
            match (shared, mirrored) {
                (true, false) => KEPT_SHARED,
                (true, true) => KEPT_SHARED_MIRRORED,
                (false, _) => KEPT_CORNERS,
            },
        );
        let have = self.meshes.get(&at);
        let mut sent = 0;
        if have.is_none_or(|m| m.rev != rev) {
            // (The same words under an old version may be other data.)
            if !good() {
                // Left under slot 0, it would go with the next draw of the
                // mesh to the stream that one is given.
                while self.pending.pop_if(|d| d.model == recorded).is_some() {}
                return Kept::Invalid;
            }
            let old = have.map_or(0, |m| m.held);
            let sizes = have.map(|m| (m.buf.size(), m.indices.as_ref().map(|b| b.size())));
            if stream_room(mesh, shared, sizes) > room.saturating_add(old) {
                // What it held is no longer the mesh's.
                self.meshes.remove(&at);
                self.kept_bytes -= old;
                return Kept::Full;
            }
            sent = self.write_stream(device, queue, at, mesh, params, mirrored);
            self.kept_bytes -= old;
            if let Some(m) = self.meshes.get_mut(&at) {
                m.rev = if sent > 0 { rev } else { 0 };
                m.held = m.buf.size() + m.indices.as_ref().map_or(0, |b| b.size());
                self.kept_bytes += m.held;
            }
        }
        self.rekey(recorded, at);
        Kept::Sent(sent)
    }

    /// The draw just recorded under the key `from` draws the stream `to`.
    pub fn rekey(&mut self, from: u64, to: u64) {
        for d in self.pending.iter_mut().rev() {
            if d.model != from {
                break;
            }
            d.model = to;
        }
    }

    /// Drop the streams of the kept mesh `key`. They are only ever under its
    /// three slots, so a scene's worth of them goes without a walk of the
    /// whole table for each.
    pub fn forget_kept(&mut self, key: u32) {
        for slot in KEPT_SLOTS {
            if let Some(m) = self.meshes.remove(&mesh_key(key, slot)) {
                self.kept_bytes -= m.held;
            }
        }
    }

    /// The kept mesh `key` has other content: what its streams hold is no
    /// mesh's and counts no more. Their buffers stay for the ones written
    /// again, until [`GpuTnl::drop_unwritten`].
    pub fn unwrite_kept(&mut self, key: u32) {
        for slot in KEPT_SLOTS {
            if let Some(m) = self.meshes.get_mut(&mesh_key(key, slot)) {
                self.kept_bytes -= m.held;
                (m.held, m.rev) = (0, 0);
            }
        }
    }

    /// Drop the streams of the kept mesh `key` that hold no writing.
    pub fn drop_unwritten(&mut self, key: u32) {
        for slot in KEPT_SLOTS {
            let at = mesh_key(key, slot);
            if self.meshes.get(&at).is_some_and(|m| m.rev == 0)
                && let Some(m) = self.meshes.remove(&at)
            {
                self.kept_bytes -= m.held;
            }
        }
    }

    /// How many times the whole table of streams was walked to drop some.
    pub fn sweeps(&self) -> u64 {
        self.sweeps
    }

    /// What the buffers of the kept meshes take.
    pub fn kept_bytes(&self) -> u64 {
        self.kept_bytes
    }

    fn count_kept(&mut self) {
        self.sweeps += 1;
        self.kept_bytes = self.meshes.values().map(|m| m.held).sum();
    }

    fn write_stream(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        model: u64,
        mesh: &DynamicMesh<'_>,
        params: &ModelParams,
        mirrored: bool,
    ) -> u64 {
        let tris = mesh.indices.as_chunks::<3>().0;
        if tris.is_empty() {
            self.meshes.remove(&model);
            return 0;
        }
        let corners = tris.len() * 3;
        let shared = self.shares(mesh.vertices.len(), corners, params);
        let count = if shared { mesh.vertices.len() } else { corners };
        let created = &mut self.buffers_created;
        let have = self.meshes.remove(&model);
        // A kept mesh's first buffer is as big as it is: most never change.
        let exact = mesh.keep.is_some() && have.is_none();
        let mut room = |label, need: u64, usage| {
            *created += 1;
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: buffer_size(need, exact),
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let need = count as u64 * MESH_VERTEX_STRIDE;
        let (buf, indices) = have.map_or((None, None), |m| (Some(m.buf), m.indices));
        let buf = buf
            .filter(|b| b.size() >= need)
            .unwrap_or_else(|| room("trino-tnl-dynamic-mesh", need, wgpu::BufferUsages::VERTEX));
        let index_bytes = index_bytes(corners);
        let mut m = GpuMesh {
            buf,
            toon_buf: None,
            surf_buf: None,
            verts: corners as u32,
            indices,
            indexed: shared,
            bytes: need + if shared { index_bytes } else { 0 },
            rev: 0,
            held: 0,
        };
        if shared && m.indices.as_ref().is_none_or(|b| b.size() < index_bytes) {
            let usage = wgpu::BufferUsages::INDEX;
            m.indices = Some(room("trino-tnl-dynamic-indices", index_bytes, usage));
        }
        // The upload memory may not be cached, and small scattered writes to
        // it cost more than the copy they save: a chunk is built in the
        // cache first, then copied whole.
        let vertices = |mut out: wgpu::WriteOnly<'_, [u8]>| {
            let mut chunk: [MeshVertex; UPLOAD_CHUNK] = bytemuck::Zeroable::zeroed();
            let mut at = 0;
            let mut put = |part: &[MeshVertex]| {
                let bytes: &[u8] = bytemuck::cast_slice(part);
                out.slice(at..at + bytes.len()).copy_from_slice(bytes);
                at += bytes.len();
            };
            if shared {
                for part in mesh.vertices.chunks(UPLOAD_CHUNK) {
                    for (d, o) in part.iter().zip(&mut chunk) {
                        *o = dynamic_vertex(d, mesh.uvs, [0.0; 3]);
                    }
                    put(&chunk[..part.len()]);
                }
            } else {
                for part in tris.chunks(UPLOAD_CHUNK / 3) {
                    for (t, corners) in part.iter().zip(chunk.as_chunks_mut::<3>().0) {
                        dynamic_corners(mesh, t, corners);
                    }
                    put(&chunk[..part.len() * 3]);
                }
            }
        };
        let write = |buf: &wgpu::Buffer, bytes: u64| {
            queue.write_buffer_with(buf, 0, wgpu::BufferSize::new(bytes)?)
        };
        // (`None`: the device is lost, and the frame with it.)
        let mut written = None;
        if let Some(mut view) = write(&m.buf, need) {
            vertices(view.slice(..));
            written = Some(need);
        }
        if let (true, Some(indices)) = (shared, &m.indices) {
            written = written.and_then(|n| {
                let mut view = write(indices, index_bytes)?;
                let mut out = view.slice(..);
                let mut chunk = [0u16; 3 * 256];
                let mut at = 0;
                for part in tris.chunks(256) {
                    for (t, o) in part.iter().zip(chunk.as_chunks_mut::<3>().0) {
                        *o = if mirrored { [t[0], t[2], t[1]] } else { *t };
                    }
                    let mut len = part.len() * 3;
                    if len % 2 != 0 {
                        chunk[len] = 0;
                        len += 1;
                    }
                    let bytes: &[u8] = bytemuck::cast_slice(&chunk[..len]);
                    out.slice(at..at + bytes.len()).copy_from_slice(bytes);
                    at += bytes.len();
                }
                Some(n + index_bytes)
            });
        }
        if written.is_none() {
            m.verts = 0;
        }
        self.meshes.insert(model, m);
        written.unwrap_or(0)
    }

    /// Vertex buffers created for meshes so far.
    pub fn buffers_created(&self) -> u64 {
        self.buffers_created
    }

    /// Drop mesh `model`'s stream (its blob changed: re-uploaded on the
    /// next draw).
    /// A model with submeshes keeps one stream per submesh: all of them go.
    pub fn forget_mesh(&mut self, model: u32) {
        self.meshes.retain(|k, _| (*k >> 8) != model as u64);
        let paints = &mut self.paints;
        self.paint_of.retain(|&(_, of), &mut (_, number)| {
            let stays = (of >> 8) != model as u64;
            if !stays {
                paints.remove(&number);
            }
            stays
        });
        self.count_kept();
    }

    /// The textures of the draw calls `first..first + count`.
    pub fn textures(&self, first: u32, count: u32) -> impl Iterator<Item = &TexKey> {
        let calls = &self.batches[first as usize..(first + count) as usize];
        calls.iter().filter_map(|b| b.texture.as_ref())
    }

    /// Any of them may be the one the GPU refused, but those of the models
    /// `sure` says.
    pub fn forget_meshes(&mut self, sure: impl Fn(u32) -> bool) {
        self.meshes.retain(|k, _| sure((*k >> 8) as u32));
        // (A run's buffer may be the refused one: it is written again, and
        // so are the painted instances' streams.)
        self.plants.clear();
        self.paints.clear();
        self.paint_of.clear();
        self.count_kept();
    }

    /// Whether the stream under `key` ([`mesh_key`]) is resident.
    pub fn has_mesh(&self, key: u64) -> bool {
        self.meshes.contains_key(&key)
    }

    /// Resident vertex and index bytes (every uploaded mesh), the kept
    /// plants' instances and the painted instances' surface streams.
    pub fn resident_bytes(&self) -> u64 {
        let meshes: u64 = self.meshes.values().map(|m| m.bytes).sum();
        let paints: u64 = self.paints.values().map(wgpu::Buffer::size).sum();
        meshes + paints + self.plants.values().map(|p| p.buf.size()).sum::<u64>()
    }

    /// [`shares_vertices`], but under a view that tells a triangle's corners
    /// apart.
    fn shares(&self, vertices: usize, indices: usize, params: &ModelParams) -> bool {
        !self.view.is_some_and(|v| v.corners) && shares_vertices(vertices, indices, params)
    }

    /// Forget the last frame's streams.
    pub fn begin_frame(&mut self) {
        self.ctxs.clear();
        self.last_ctx = None;
        self.joint_rows.truncate(3);
        self.joint_last = 0;
        self.instances.clear();
        self.batches.clear();
        self.marches_cut = 0;
        self.frame += 1;
        let frame = self.frame;
        self.plants.retain(|_, k| frame - k.used <= KEPT_FRAMES);
        self.tags.clear();
        self.end_batch();
    }

    /// The wind of the draws that follow.
    pub fn set_wind(&mut self, rows: [[f32; 4]; 3]) {
        self.wind = rows;
    }

    /// Record a draw of `instances` copies of `key.mesh` with `ctx`. A
    /// translucent, additive or water draw becomes one item per copy, each with the
    /// view depth it sorts by.
    pub fn draw(&mut self, ctx: &TnlContext, key: DrawKey<'_>, instances: &[GpuInstance]) {
        if instances.is_empty() {
            return;
        }
        self.view = key.view;
        let c = MeshCtx {
            wind: self.wind,
            ..mesh_ctx(ctx)
        };
        if self.last_ctx != Some(c) {
            self.ctxs.push(c);
            self.last_ctx = Some(c);
        }
        let mut pose = affine::Pose::STILL;
        let joints = if key.mesh.joint_count() == 0 {
            0
        } else {
            let n = key.mesh.pose(key.params.anim, &mut self.skin[..]);
            // The block starts at the next uniform offset alignment and
            // holds just this pose's joints.
            let align_rows = (self.joint_align / 16).max(1) as usize;
            let at = self.joint_rows.len().next_multiple_of(align_rows);
            self.joint_rows.resize(at, [0.0; 4]);
            for m in &self.skin[..n] {
                self.joint_rows.extend_from_slice(&m.m);
            }
            self.joint_last = (at * 16) as u32;
            pose = affine::Pose::of(key.mesh, &self.skin[..n]);
            self.joint_last
        };
        let draw = GpuDraw {
            model: key.model,
            ctx: self.ctxs.len() as u32 - 1,
            joints,
            texture: key.texture,
            paint: key.paint,
            double_sided: key.params.double_sided,
            lit: key.lit,
            toon: key.toon,
            outline: key.outline,
            linear: key.linear,
            cutout: key.cutout && key.pass == MeshPass::Opaque,
            mirrored: false,
            pass: key.pass,
            order: order_rank(key.params),
            depth: f32::INFINITY,
            center: Vec3::ZERO,
            radius: 0.0,
            first: self.pending_inst.len() as u32,
            count: 0,
            dropped: false,
            kept: None,
            past: false,
        };
        // A run of opaque copies wound the same way is one item, so is every
        // copy of a sorted draw. The back faces alone are the front ones of
        // the triangles wound the other way, so they need no pipeline.
        let behind = key.back_faces && !key.params.double_sided;
        // (A run is past its march's end when each of its copies is.)
        let mut run = GpuDraw { past: true, ..draw };
        let past = |inst: &GpuInstance| march_past(ctx, key.mesh, inst, joints, key.march_end);
        for inst in instances {
            let mut shape = pose.under(key.mesh, &Mat34 { m: inst.model });
            shape.mirrored = shape.mirrored != behind;
            let at = self.pending_inst.len() as u32;
            let inst = shaped_instance(*inst, shape);
            self.pending_inst.push(inst);
            if let Some(note) = key.view {
                self.pending_tags.push(view_misc(&key, &inst, note));
            }
            if key.pass == MeshPass::Opaque {
                if run.mirrored != shape.mirrored && run.count > 0 {
                    self.pending.push(run);
                    run = GpuDraw {
                        first: at,
                        count: 0,
                        depth: f32::INFINITY,
                        past: true,
                        ..run
                    };
                }
                run.mirrored = shape.mirrored;
                run.count += 1;
                run.past = run.past && past(&inst);
                // The nearest copy's: the call hides what is behind that one.
                let mv = Mat34 { m: inst.model_view };
                let depth = trino_core::render3d::pc_sort_depth(key.mesh, &mv, ctx.near());
                run.depth = run.depth.min(depth);
                continue;
            }
            let mv = Mat34 { m: inst.model_view };
            let (center, radius) = placed_sphere(key.mesh, &mv);
            self.pending.push(GpuDraw {
                depth: trino_core::render3d::pc_sort_depth(key.mesh, &mv, ctx.near()),
                center,
                radius,
                mirrored: shape.mirrored,
                first: at,
                count: 1,
                past: past(&inst),
                ..draw
            });
        }
        if run.count > 0 {
            self.pending.push(run);
        }
    }

    /// The draws recorded in this batch: the last one is this less one.
    pub fn recorded(&self) -> usize {
        self.pending.len()
    }

    /// Settle a draw recorded on both paths: this one's goes, or stays and
    /// sorts at `depth`.
    pub fn settle(&mut self, draw: usize, depth: Option<f32>) {
        if let Some(d) = self.pending.get_mut(draw) {
            match depth {
                Some(z) => d.depth = z,
                None => d.dropped = true,
            }
        }
    }

    /// Whether [`paint_stream`](Self::paint_stream) of the same would make
    /// nothing.
    pub(super) fn has_paint(&self, (mask, model, rev): (u32, u64, u64)) -> bool {
        (self.paint_of.get(&(mask, model))).is_some_and(|&(made, _)| made == rev)
    }

    /// The stream of `mesh` painted by mask `mask` (`surf`, per vertex of the
    /// mesh): made once for the mesh's revision, and named by the number a
    /// [`DrawKey`] takes.
    pub(super) fn paint_stream(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        (mask, model, rev): (u32, u64, u64),
        mesh: &Mesh<'_>,
        surf: &[[u8; 4]],
    ) -> u32 {
        if let Some(&(made, number)) = self.paint_of.get(&(mask, model)) {
            if made == rev {
                return number;
            }
            self.paints.remove(&number);
        }
        let stream = super::palette::surf_vertices(mesh, Some(surf));
        let bytes: &[u8] = bytemuck::cast_slice(&stream);
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-tnl-paint"),
            size: bytes.len().max(4) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buf, 0, bytes);
        self.buffers_created += 1;
        self.paints_made += 1;
        let number = self.paints_made;
        self.paints.insert(number, buf);
        self.paint_of.insert((mask, model), (rev, number));
        number
    }

    /// Let go of the streams of mask `mask` (replaced or removed).
    pub(super) fn forget_paint(&mut self, mask: u32) {
        let paints = &mut self.paints;
        self.paint_of.retain(|&(of, _), &mut (_, number)| {
            if of == mask {
                paints.remove(&number);
            }
            of != mask
        });
    }

    /// What the surface stream of a painted instance of `mesh` takes.
    pub(super) fn paint_bytes(mesh: &Mesh<'_>) -> u32 {
        (mesh.index_count / 3 * 3 * std::mem::size_of::<super::palette::SurfVertex>()) as u32
    }

    /// The surfaces a palette draw of `mesh` reads.
    fn surf_stream<'a>(&'a self, paint: u32, mesh: &'a GpuMesh) -> Option<&'a wgpu::Buffer> {
        match paint {
            0 => mesh.surf_buf.as_ref(),
            p => self.paints.get(&p),
        }
    }

    /// Where the batch's sorted copies are, water aside: it is always last.
    pub fn sorted_reach(&self, ctx: &TnlContext) -> impl Iterator<Item = (usize, Other)> {
        let sorted = |d: &GpuDraw| !matches!(d.pass, MeshPass::Opaque | MeshPass::Water);
        (self.pending.iter().enumerate())
            .filter(move |(_, d)| sorted(d))
            .map(|(i, d)| {
                // (A copy has one place in the order, whatever its size.)
                // A pose, or a swell, takes a copy out of its sphere: it is
                // anywhere on the picture, at its own place in the order.
                let copy = &self.pending_inst[d.first as usize];
                let swells = copy.misc[2] & FLAG_SWELL != 0 || copy.misc[3] & SWAY_MASK != 0;
                let still = d.joints == 0 && !swells;
                let radius = if still { d.radius } else { f32::INFINITY };
                let mut reach = Reach::of_sphere(ctx, d.order, d.center, radius);
                (reach.near, reach.far) = (d.depth, d.depth);
                let adds = d.pass == MeshPass::Add;
                (i, Other { reach, adds })
            })
    }

    /// How many draws wait: [`GpuTnl::take_probe`]'s mark.
    pub fn waiting(&self) -> usize {
        self.pending.len()
    }

    /// Take back the draw added since `mark` (one plant drawn to learn how);
    /// `None` when what was added is not one plain opaque draw.
    pub(super) fn take_probe(&mut self, mark: usize) -> Option<Probe> {
        let draw = *self.pending.get(mark)?;
        let words = self.pending_inst.get(draw.first as usize).copied();
        let one = self.pending.len() == mark + 1
            && draw.count == 1
            && draw.pass == MeshPass::Opaque
            && !(draw.toon || draw.outline || draw.mirrored)
            && self.view.is_none();
        self.pending.truncate(mark);
        self.pending_inst.truncate(draw.first as usize);
        // A tint of the draw's own (a palette's mean color, with no light set
        // left) would be lost: `push_plants` writes each plant's.
        let words = words.filter(|w| one && w.misc[0] == pack(Color::WHITE))?;
        let words = (words.misc[2], words.misc[3], words.palette);
        Some(Probe { draw, words })
    }

    /// Draw `run`'s plants as `probe` was drawn, from their own buffer,
    /// kept under `key` (the plants and [`PlantWords`]) and written here when
    /// it is new. Returns the bytes written.
    pub(super) fn push_plants(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        probe: &Probe,
        key: u64,
        run: &trino_core::foliage::PlantRun<'_>,
        depth: f32,
    ) -> u32 {
        let (d, words) = (probe.draw, probe.words);
        let mut sent = 0;
        if !self.plants.contains_key(&key) {
            let plants: Vec<GpuInstance> = run
                .run
                .plants()
                .map(|p| GpuInstance {
                    model: p.matrix().m,
                    model_view: [[0.0; 4]; 3],
                    misc: [pack(p.tint), u32::from(p.rank), words.0, words.1],
                    palette: words.2,
                })
                .collect();
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-plants"),
                size: core::mem::size_of_val(&plants[..]) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buf, 0, bytemuck::cast_slice(&plants));
            sent = buf.size() as u32;
            // (The host asks the GPU whether it had room.)
            self.buffers_created += 1;
            let used = self.frame;
            self.plants.insert(key, PlantBuf { buf, used });
        }
        if let Some(k) = self.plants.get_mut(&key) {
            k.used = self.frame;
        }
        // Its own context: the view's, with how the plants thin.
        let v = run.view;
        let mut c = self.ctxs[d.ctx as usize];
        c.origin[3] = 1.0;
        c.thin = [v.near, v.far, v.thin, v.density];
        // Thinned from the view's eye, which need not be the camera's.
        (c.view_x[3], c.view_up[3], c.view_z[3]) = (v.eye.x, v.eye.y, v.eye.z);
        if self.last_ctx != Some(c) {
            self.ctxs.push(c);
            self.last_ctx = Some(c);
        }
        self.pending.push(GpuDraw {
            ctx: self.ctxs.len() as u32 - 1,
            count: run.count,
            depth,
            kept: Some(key),
            past: false,
            ..d
        });
        sent
    }

    /// Whether the run under `key` is on the GPU already.
    pub fn keeps_plants(&self, key: u64) -> bool {
        self.plants.contains_key(&key)
    }

    /// Any draw since the last [`GpuTnl::end_batch`]?
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Any opaque draw not yet flushed?
    pub fn has_opaque(&self) -> bool {
        !self.opaque_done && self.pending.iter().any(|d| d.pass == MeshPass::Opaque)
    }

    /// Any translucent, additive or water draw waiting for [`GpuTnl::emit`]?
    pub fn has_sorted(&self) -> bool {
        (self.pending.iter()).any(|d| d.pass != MeshPass::Opaque && !d.dropped)
    }

    /// Close the current batch's opaque draws: sort them by their order
    /// ([`order_rank`]), the solid ones before those with holes, from near to
    /// far by [`band`], so that what is hidden is seldom shaded, and in a
    /// band by pipeline, texture, mesh, context and joints; merge the runs into instanced
    /// draw calls and return the frame's draw calls it added. The batch's
    /// translucent, additive and water draws wait for [`GpuTnl::emit`].
    pub fn flush_opaque(&mut self) -> Range<u32> {
        let start = self.batches.len() as u32;
        if self.opaque_done {
            return start..start;
        }
        self.opaque_done = true;
        let pending = &self.pending;
        let mut order: Vec<usize> = (0..pending.len())
            .filter(|&i| pending[i].pass == MeshPass::Opaque)
            .collect();
        let bands = self.bands;
        order.sort_by_key(|&i| {
            let d = &pending[i];
            (
                opaque_rank(d.order, d.cutout, d.depth, bands),
                d.lit,
                d.toon,
                d.outline,
                d.linear,
                d.double_sided,
                d.mirrored,
                d.texture.map_or(0, |t| t.group() + 1),
                d.model,
                d.ctx,
                d.joints,
                i,
            )
        });
        let order: Vec<u32> = order.into_iter().map(|i| i as u32).collect();
        self.push_runs(&order);
        start..self.batches.len() as u32
    }

    /// The batch's translucent and additive draws, or with `water` its
    /// water surfaces, back to front:
    /// `(order, painter key, draw)`: the lower order first
    /// ([`order_rank`]), then the key, ordered like the CPU path's
    /// [`trino_core::render3d::painter_key`]s (farther first, then in
    /// submission order) so the renderer can merge both streams. Additive
    /// draws share the translucent ones' stream: adding commutes, blending
    /// over what was added doesn't, so they need a place in it.
    pub fn sorted(&self, water: bool) -> Vec<(u8, u64, u32)> {
        let mut keys: Vec<(u8, u64, u32)> = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.dropped)
            .filter(|(_, d)| match d.pass {
                MeshPass::Opaque => false,
                MeshPass::Blend | MeshPass::Add | MeshPass::Multiply => !water,
                MeshPass::Water => water,
            })
            .map(|(i, d)| {
                let order = if water { 0 } else { d.order };
                (
                    order,
                    trino_core::render3d::painter_key(d.depth, i),
                    i as u32,
                )
            })
            .collect();
        keys.sort_unstable();
        keys
    }

    /// Draw calls for the batch's draws `ids` (from [`GpuTnl::sorted`]) in
    /// that order: consecutive copies of one mesh, context, pose, texture
    /// and pipeline share an instanced call (instances rasterize in order,
    /// so the blending order holds). A double-sided translucent run draws
    /// its back faces, then its front faces. Returns the frame's draw calls
    /// it added.
    pub fn emit(&mut self, ids: &[u32]) -> Range<u32> {
        let start = self.batches.len() as u32;
        self.push_runs(ids);
        start..self.batches.len() as u32
    }

    /// Forget the batch's draws (every pass emitted).
    pub fn end_batch(&mut self) {
        self.pending.clear();
        self.pending_inst.clear();
        self.pending_tags.clear();
        self.opaque_done = false;
    }

    /// Copy the draws `ids`' instances to the frame's stream in that order
    /// and add their draw calls, merging consecutive draws that
    /// [`GpuDraw::joins`].
    fn push_runs(&mut self, ids: &[u32]) {
        let mut at = 0;
        while at < ids.len() {
            let head = self.pending[ids[at] as usize];
            let mut end = at + 1;
            // A double-sided translucent copy draws its back faces, then its
            // front faces: copies in one call would lay a far copy's front
            // over a near copy's back, so each is its own pair of calls.
            let alone = head.pass == MeshPass::Blend && head.double_sided;
            while !alone && end < ids.len() && self.pending[ids[end] as usize].joins(&head) {
                end += 1;
            }
            let first = self.instances.len() as u32;
            // One near copy keeps the whole call marched.
            let past = ids[at..end].iter().all(|&i| self.pending[i as usize].past);
            self.marches_cut += past as u32;
            for &i in &ids[at..end] {
                let d = self.pending[i as usize];
                if d.kept.is_some() {
                    continue;
                }
                let src = &self.pending_inst[d.first as usize..(d.first + d.count) as usize];
                self.instances.extend_from_slice(src);
                if self.view.is_some() {
                    let tags = d.first as usize..(d.first + d.count) as usize;
                    self.tags.extend_from_slice(&self.pending_tags[tags]);
                }
            }
            let instances = match head.kept {
                Some(_) => 0..head.count,
                None => first..self.instances.len() as u32,
            };
            let faces: &[Faces] = match (head.pass, head.double_sided) {
                (MeshPass::Blend, true) => &[Faces::Back, Faces::Front],
                (_, true) => &[Faces::Both],
                (_, false) => &[Faces::Front],
            };
            for &f in faces {
                self.batches.push(GpuBatch {
                    model: head.model,
                    paint: head.paint,
                    ctx: head.ctx,
                    joints: head.joints,
                    texture: head.texture,
                    pipe: pipe_index(head.pass, f, head.lit, head.cutout) as u8,
                    lit: head.lit,
                    toon: head.toon,
                    outline: head.outline,
                    linear: head.linear,
                    cutout: head.cutout,
                    mirrored: head.mirrored,
                    pass: head.pass,
                    instances: instances.clone(),
                    kept: head.kept,
                    past,
                });
            }
            at = end;
        }
    }

    /// The frame's draw calls (textures to bind before a pass).
    pub fn batches(&self, range: Range<u32>) -> &[GpuBatch] {
        &self.batches[range.start as usize..range.end as usize]
    }

    /// Write the frame's contexts, joint blocks and instances, growing the
    /// buffers (and the bind group) as needed. Returns the bytes written.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> u32 {
        if self.batches.is_empty() {
            return 0;
        }
        let mut grown = false;
        let ctx_bytes = strided(&self.ctxs, self.ctx_stride);
        if ctx_bytes.len() as u64 > self.ctx_buf.size() {
            self.ctx_buf = uniform(
                device,
                "trino-tnl-ctx",
                (ctx_bytes.len() as u64).next_power_of_two(),
            );
            grown = true;
        }
        self.rewind(device, queue);
        self.ensure_default_toon(device, queue);
        let joint_bytes: &[u8] = bytemuck::cast_slice(&self.joint_rows);
        // The last block's whole binding window must lie in the buffer,
        // though a narrow pose writes only the start of it.
        let joint_need = (joint_bytes.len() as u64).max(self.joint_last as u64 + JOINT_BLOCK_BYTES);
        if joint_need > self.joint_buf.size() {
            self.joint_buf = uniform(device, "trino-tnl-joints", joint_need.next_power_of_two());
            grown = true;
        }
        if grown {
            self.bg = bind_group(device, &self.bgl, &self.ctx_buf, &self.joint_buf);
        }
        let inst_bytes: &[u8] = bytemuck::cast_slice(&self.instances);
        if inst_bytes.len() as u64 > self.inst_buf.size() {
            self.inst_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-tnl-instances"),
                size: (inst_bytes.len() as u64).next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        queue.write_buffer(&self.ctx_buf, 0, &ctx_bytes);
        queue.write_buffer(&self.joint_buf, 0, joint_bytes);
        queue.write_buffer(&self.inst_buf, 0, inst_bytes);
        (ctx_bytes.len() + joint_bytes.len() + inst_bytes.len()) as u32
    }

    /// Room in [`GpuTnl::rewound`] for the longest mirrored mesh of the frame
    /// (nothing when none is).
    fn rewind(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let own = |b: &GpuBatch| self.meshes.get(&b.model).filter(|m| !m.indexed);
        let verts = |b: &GpuBatch| own(b).map_or(0, |m| m.verts);
        let need = self.batches.iter().filter(|b| b.mirrored).map(verts).max();
        let Some(need) = need.filter(|&n| n > 0) else {
            return;
        };
        let have = self.rewound.as_ref().map_or(0, |b| b.size());
        if have >= need as u64 * 4 {
            return;
        }
        let tris = (need / 3).next_power_of_two();
        let corners: Vec<u32> = (0..tris)
            .flat_map(|t| [3 * t, 3 * t + 2, 3 * t + 1])
            .collect();
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-tnl-rewound"),
            size: corners.len() as u64 * 4,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buf, 0, bytemuck::cast_slice(&corners));
        self.rewound = Some(buf);
    }

    /// Room in [`GpuTnl::default_toon_buf`] for the largest mesh without a
    /// `TOON` section drawn with toon this frame (nothing when none is).
    fn ensure_default_toon(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let need = self
            .batches
            .iter()
            .filter(|b| b.toon || b.outline)
            .filter_map(|b| self.meshes.get(&b.model))
            .filter(|m| m.toon_buf.is_none())
            .map(|m| {
                if m.indexed {
                    (m.buf.size() / MESH_VERTEX_STRIDE) as u32
                } else {
                    m.verts
                }
            })
            .max()
            .unwrap_or(0);
        if need == 0 {
            return;
        }
        let stride = super::toon::TOON_VERTEX_STRIDE;
        let have = self.default_toon_buf.as_ref().map_or(0, |b| b.size());
        if have >= need as u64 * stride {
            return;
        }
        let count = need.next_power_of_two() as usize;
        let data = vec![super::toon::ToonVertex::DEFAULT; count];
        let bytes: &[u8] = bytemuck::cast_slice(&data);
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-tnl-toon-default"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buf, 0, bytes);
        self.default_toon_buf = Some(buf);
    }

    /// Whether any draw call of `range` is lit (its pass needs the light
    /// sets written).
    pub fn any_lit(&self, range: Range<u32>) -> bool {
        self.batches(range)
            .iter()
            .any(|b| b.lit && b.linear.is_none())
    }

    /// Whether any draw call of `range` uses toon ramp or outline pipelines:
    /// `(any_base_toon, any_linear_toon)`.
    pub fn any_toon(&self, range: Range<u32>) -> (bool, bool) {
        let mut base = false;
        let mut lin = false;
        for b in self.batches(range) {
            if b.toon || b.outline {
                if b.linear.is_some() {
                    lin = true;
                } else {
                    base = true;
                }
            }
        }
        (base, lin)
    }

    /// Mark in `needed` the pipelines the draw calls of `range` with a
    /// surface's maps or a palette (`surface.rs`) take: by fill, by tier
    /// (base, linear) and by relief (`kind` of the draw's key).
    pub fn any_surface(
        &self,
        range: Range<u32>,
        kind: &dyn Fn(TexKey) -> (Fill, Relief),
        needed: &mut [[[bool; Relief::COUNT]; 2]; Fill::ALL.len()],
    ) {
        for b in self.batches(range) {
            if let Some(t) = b.texture.filter(|t| t.has_maps()) {
                let (fill, relief) = kind(t);
                let of = &mut needed[fill as usize][b.linear.is_some() as usize];
                // (A march is asked for while its surface is still far, so
                // that coming near it finds the pipeline there.)
                of[relief as usize] = true;
                of[b.relief(relief) as usize] = true;
            }
        }
    }

    /// Record the draw calls `range` into `pass` (`ms`: the multisampled
    /// pipelines). `texture` gives a draw's group 1, `lights` the lit
    /// draws' group 3, `water` the water draws', `linear` the linear tier's
    /// pipelines and group 3. Returns the calls.
    #[allow(clippy::too_many_arguments)]
    pub fn record<'a>(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        range: Range<u32>,
        ms: bool,
        hdr: bool,
        texture: &dyn Fn(Option<TexKey>) -> &'a wgpu::BindGroup,
        lights: &wgpu::BindGroup,
        water: &wgpu::BindGroup,
        linear: Option<(&Family<LINEAR_MESH_PIPES>, &wgpu::BindGroup)>,
        blend: Option<&BlendPipes>,
        toon_base: Option<&super::toon::ToonPipes>,
        toon_linear: Option<(&super::toon::ToonPipes, &wgpu::BindGroup)>,
        // Surfaces' and palettes', by [`Fill`], in the base tier and in the
        // linear one, by relief; `kind` says which a draw's key takes.
        maps: [[[Option<&super::surface::SurfacePipes>; Relief::COUNT]; 2]; Fill::ALL.len()],
        kind: &dyn Fn(TexKey) -> (Fill, Relief),
    ) -> u32 {
        let pipes = match (
            &self.ms_pipelines,
            ms,
            &self.hdr_pipelines[ms as usize],
            hdr,
        ) {
            (_, _, Some(p), true) => p,
            (Some(p), true, _, false) => p,
            _ => &self.pipelines,
        };
        let mut calls = 0;
        pass.set_vertex_buffer(1, self.inst_buf.slice(..));
        for b in self.batches(range) {
            let Some(mesh) = self.meshes.get(&b.model) else {
                continue;
            };
            if b.outline {
                let Some(tbuf) = mesh.toon_buf.as_ref().or(self.default_toon_buf.as_ref()) else {
                    continue;
                };
                let tp = if b.linear.is_some() {
                    toon_linear.map(|(tp, _)| tp)
                } else {
                    toon_base
                };
                let Some(tp) = tp else {
                    continue;
                };
                pass.set_pipeline(tp.outline.get(0));
                pass.set_vertex_buffer(2, tbuf.slice(..));
            } else if b.toon {
                let Some(tbuf) = mesh.toon_buf.as_ref().or(self.default_toon_buf.as_ref()) else {
                    continue;
                };
                if let Some(block) = b.linear {
                    let Some((tp, sets)) = toon_linear else {
                        continue;
                    };
                    pass.set_pipeline(tp.mesh.get(linear_slot(b.pipe as usize)));
                    pass.set_bind_group(3, sets, &[linear::block_offset(block)]);
                } else {
                    let Some(tp) = toon_base else {
                        continue;
                    };
                    pass.set_pipeline(tp.mesh.get(linear_slot(b.pipe as usize)));
                    pass.set_bind_group(3, lights, &[]);
                }
                pass.set_vertex_buffer(2, tbuf.slice(..));
            } else if let Some(t) = b.texture.filter(|t| t.has_maps())
                && b.linear.is_none()
            {
                let (fill, relief) = kind(t);
                let Some(pipes) = maps[fill as usize][0][b.relief(relief) as usize] else {
                    continue;
                };
                if t.palette != 0 {
                    // (A palette is only ever named by a mesh with a stream.)
                    let Some(surf) = self.surf_stream(b.paint, mesh) else {
                        continue;
                    };
                    pass.set_vertex_buffer(2, surf.slice(..));
                }
                // (The lights are bound below, as any lit draw's.)
                pass.set_pipeline(pipes.mesh.get(linear_slot(b.pipe as usize)));
            } else if let Some(block) = b.linear {
                let Some((pipes, sets)) = linear else {
                    continue;
                };
                let pipes = match b.texture {
                    Some(t) if t.has_maps() => {
                        if t.palette != 0 {
                            let Some(surf) = self.surf_stream(b.paint, mesh) else {
                                continue;
                            };
                            pass.set_vertex_buffer(2, surf.slice(..));
                        }
                        let (fill, relief) = kind(t);
                        match maps[fill as usize][1][b.relief(relief) as usize] {
                            Some(p) => &p.mesh,
                            None => continue,
                        }
                    }
                    _ => pipes,
                };
                pass.set_pipeline(pipes.get(linear_slot(b.pipe as usize)));
                pass.set_bind_group(3, sets, &[linear::block_offset(block)]);
            } else if let Some(twins) = blend {
                // On the sRGB view and in a copy a run holds only
                // translucent, additive and water draws; in a linear scene,
                // all of them.
                if !twins.has(b.pipe as usize) {
                    continue;
                }
                pass.set_pipeline(twins.get(b.pipe as usize));
            } else {
                pass.set_pipeline(pipes.get(b.pipe as usize));
            }
            if b.outline || b.toon || b.linear.is_some() {
                // Bound above (outline uses only groups 0..2).
            } else if b.pass == MeshPass::Water {
                pass.set_bind_group(3, water, &[]);
            } else if b.lit {
                pass.set_bind_group(3, lights, &[]);
            }
            self.draw_batch(pass, b, mesh, texture(b.texture));
            calls += 1;
        }
        calls
    }

    /// Draw `b` with the pipeline and the group 3 that are set.
    fn draw_batch(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        b: &GpuBatch,
        mesh: &GpuMesh,
        texture: &wgpu::BindGroup,
    ) {
        let kept = b.kept.and_then(|k| self.plants.get(&k));
        let instances = kept.map_or(&self.inst_buf, |k| &k.buf);
        pass.set_vertex_buffer(1, instances.slice(..));
        pass.set_bind_group(1, texture, &[]);
        pass.set_bind_group(
            2,
            &self.bg,
            &[(b.ctx as u64 * self.ctx_stride) as u32, b.joints],
        );
        pass.set_vertex_buffer(0, mesh.buf.slice(..));
        if let Some(indices) = mesh.indices.as_ref().filter(|_| mesh.indexed) {
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint16);
            pass.draw_indexed(0..mesh.verts, 0, b.instances.clone());
        } else if let Some(corners) = self.rewound.as_ref().filter(|_| b.mirrored) {
            pass.set_index_buffer(corners.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.verts, 0, b.instances.clone());
        } else {
            pass.draw(0..mesh.verts, b.instances.clone());
        }
    }

    /// Number draw call `batch` for the frame's debug view (the two passes
    /// over a double-sided translucent copy are one draw) and say what it
    /// is; `None` for one that no view draws: a toon outline's hull.
    pub(super) fn view_call(&mut self, batch: u32, number: &mut u32) -> Option<ViewCall> {
        let b = &self.batches[batch as usize];
        if b.outline || !self.meshes.contains_key(&b.model) {
            return None;
        }
        let (pass, faces, _, cutout) = pipe_kind(b.pipe as usize);
        for i in b.instances.clone() {
            if let Some(tag) = self.tags.get_mut(i as usize) {
                tag[1] = tag[1] & !debug_view::CALL | *number & debug_view::CALL;
            }
        }
        *number += (faces != Faces::Back) as u32;
        Some(ViewCall {
            opaque: pass == MeshPass::Opaque,
            cutout,
            read: super::debug_view::Read::of(b.texture),
            layers: b.texture.map_or(0, |t| t.layers),
            faces,
        })
    }

    /// The [`view_misc`] of the frame's instances, for vertex buffer 2.
    pub(super) fn view_tags(&self) -> &[u8] {
        bytemuck::cast_slice(&self.tags)
    }

    /// Draw `batch` again with the view's pipeline, which is set.
    pub(super) fn record_view<'a>(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        batch: u32,
        texture: &dyn Fn(Option<TexKey>) -> &'a wgpu::BindGroup,
    ) {
        let b = &self.batches[batch as usize];
        if let Some(mesh) = self.meshes.get(&b.model) {
            if b.texture.is_some_and(|t| t.palette != 0) {
                // (A palette is only ever named by a mesh with a stream.)
                let Some(surf) = self.surf_stream(b.paint, mesh) else {
                    return;
                };
                pass.set_vertex_buffer(3, surf.slice(..));
            }
            pass.set_vertex_buffer(1, self.inst_buf.slice(..));
            self.draw_batch(pass, b, mesh, texture(b.texture));
        }
    }
}

/// What [`cutoff_instance`] wrote.
fn cut_of_instance(inst: &GpuInstance) -> Cut {
    let (first, w) = (inst.palette[3] >> 24, inst.misc[3]);
    Cut::of_bits((first | (w >> 19 & 15) << 8 | (w >> 31) << 12) as u16)
}

/// The `misc` that `vs_view` reads of a copy of `key`'s draw in its
/// instance's place: the same but for what no view shows, where the draw's
/// tag goes ([`debug_view::tag`], [`debug_view::cut_tag`]; `debug_view_mesh.wgsl`
/// puts it together again). `y`, the emissive: the draw call and the cut. In
/// `z`, over the light set, the lamps and a gloss only a lit draw has: 8..16
/// the gloss, 16..19 the water set, 19..22 the LOD's slot, 22 water, 23 the
/// linear light. The metal is in the palette already, `FLAG_PAINTED` in `z`.
fn view_misc(key: &DrawKey<'_>, inst: &GpuInstance, note: ViewNote) -> [u32; 4] {
    let [x, _, z, w] = inst.misc;
    let water = (key.pass == MeshPass::Water).then_some(z >> 16 & 7);
    let cut = key.cutout.then(|| cut_of_instance(inst));
    let tag = debug_view::tag(key.params, note, false, water);
    let held = (tag & 255) << 8
        | (tag >> 21 & 7) << 16
        | (tag >> 16 & 7) << 19
        | (water.is_some() as u32) << 22
        | (key.linear.is_some() as u32) << 23;
    [
        x,
        debug_view::cut_tag(key.pass == MeshPass::Opaque, cut, note.shows),
        z & !0x0FFF_FF00 | held,
        w,
    ]
}

/// What a compressed texture's alpha does ([`super::SpriteAlpha`]), read
/// from its blocks: BC1's alpha is one bit (a mask whenever it has any);
/// BC3's texel values are classified as they decode; BC7 and the Web's
/// formats can't be read cheaply, so any alpha blends (a host with the
/// master passes the class instead).
pub fn bc_alpha_class(format: super::CompressedFormat, blocks: &[u8]) -> super::SpriteAlpha {
    use super::CompressedFormat as F;
    use super::SpriteAlpha;
    match format {
        F::Bc1 if bc_alpha(format, blocks) => SpriteAlpha::Cutout,
        F::Bc3 => SpriteAlpha::of_values(blocks.as_chunks::<16>().0.iter().flat_map(|b| {
            let values = bc3_alpha(b);
            let bits = u64::from_le_bytes([b[2], b[3], b[4], b[5], b[6], b[7], 0, 0]);
            (0..16).map(move |t| values[((bits >> (3 * t)) & 7) as usize])
        })),
        F::Bc1 | F::Bc7 => bc_alpha(format, blocks).into(),
        F::Etc2Rgb8 | F::Bc4 | F::Bc5 => SpriteAlpha::Opaque,
        F::Etc2Rgba8 | F::Astc4x4 => SpriteAlpha::Blend,
    }
}

/// A BC3 alpha block's eight values (the 3-bit indices' table).
fn bc3_alpha(b: &[u8; 16]) -> [u8; 8] {
    let (a0, a1) = (b[0] as u32, b[1] as u32);
    core::array::from_fn(|i| {
        let i = i as u32;
        (match i {
            0 => a0,
            1 => a1,
            i if a0 > a1 => ((8 - i) * a0 + (i - 1) * a1) / 7,
            6 => 0,
            7 => 255,
            i => ((6 - i) * a0 + (i - 1) * a1) / 5,
        }) as u8
    })
}

/// Does a block-compressed texture have a texel below full alpha? Exact for
/// BC1 (a transparent index in a three-color block) and BC3 (the alpha
/// block's values); BC7 counts as opaque only in modes without alpha
/// (0–3) and in mode 6 (the asset pipeline's) with both alpha endpoints
/// at 255, so other alpha modes keep their draws on the CPU path.
pub fn bc_alpha(format: super::CompressedFormat, blocks: &[u8]) -> bool {
    use super::CompressedFormat as F;
    match format {
        F::Bc1 => blocks.as_chunks::<8>().0.iter().any(|b| {
            let (c0, c1) = (
                u16::from_le_bytes([b[0], b[1]]),
                u16::from_le_bytes([b[2], b[3]]),
            );
            let idx = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            c0 <= c1 && (0..16).any(|t| (idx >> (2 * t)) & 3 == 3)
        }),
        F::Bc3 => blocks.as_chunks::<16>().0.iter().any(|b| {
            let values = bc3_alpha(b);
            let bits = u64::from_le_bytes([b[2], b[3], b[4], b[5], b[6], b[7], 0, 0]);
            (0..16).any(|t| values[((bits >> (3 * t)) & 7) as usize] < 255)
        }),
        F::Bc7 => blocks.as_chunks::<16>().0.iter().any(|b| {
            let bits = u128::from_le_bytes(*b);
            match b[0].trailing_zeros() {
                0..=3 => false,
                6 => {
                    let field = |at: u32, n: u32| ((bits >> at) & ((1 << n) - 1)) as u32;
                    let a0 = field(49, 7) << 1 | field(63, 1);
                    let a1 = field(56, 7) << 1 | field(64, 1);
                    a0 != 255 || a1 != 255
                }
                _ => true,
            }
        }),
        // One and two channels: no alpha at all.
        F::Bc4 | F::Bc5 => false,
        // Not read from the blocks: the caller knows (the Web's KTX2).
        F::Etc2Rgb8 => false,
        F::Etc2Rgba8 | F::Astc4x4 => true,
    }
}

/// `items` laid out `stride` bytes apart (dynamic uniform offsets).
fn strided<T: bytemuck::Pod>(items: &[T], stride: u64) -> Vec<u8> {
    let mut out = vec![0u8; items.len() * stride as usize];
    for (i, item) in items.iter().enumerate() {
        let b = bytemuck::bytes_of(item);
        let at = i * stride as usize;
        out[at..at + b.len()].copy_from_slice(b);
    }
    out
}

fn uniform(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn bind_group(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    ctx: &wgpu::Buffer,
    joints: &wgpu::Buffer,
) -> wgpu::BindGroup {
    fn entry(binding: u32, buffer: &wgpu::Buffer, size: usize) -> wgpu::BindGroupEntry<'_> {
        wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size: wgpu::BufferSize::new(size as u64),
            }),
        }
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("trino-tnl-bg"),
        layout: bgl,
        entries: &[
            entry(0, ctx, core::mem::size_of::<MeshCtx>()),
            entry(1, joints, core::mem::size_of::<JointBlock>()),
        ],
    })
}

/// The [`MESH_PIPES`] pipelines for `samples` ([`pipe_index`]): opaque
/// (back faces culled and double-sided, plain and shaded per pixel, whole
/// and cut at half alpha), translucent (blended, depth tested but never
/// written: front or back faces, plain or lit), additive (`Blend::Add`:
/// the same with `dst + src·a`, culled or double-sided) and water (`vs_mesh_water`
/// over the water sets and the scene's depth copy, blended, never written).
/// Each is built at its first use.
pub(super) fn pipelines(
    device: &wgpu::Device,
    src: &MeshSource,
    samples: u32,
    format: wgpu::TextureFormat,
) -> Family<MESH_PIPES> {
    let (device, src) = (device.clone(), src.clone());
    let water = OnceLock::new();
    Family::new(move |i| {
        let water = water.get_or_init(|| WaterSource::new(&device, &src, samples, |s| s));
        indexed_pipeline(&device, i, &src, &src.shader, water, samples, format)
    })
}

/// The pipelines a linear blend draws with (`blend.rs`), by [`pipe_index`],
/// returning linear color. The opaque ones exist only for a scene that holds
/// linear light (`opaque`): elsewhere those draws keep the encoded target.
pub(super) type BlendPipes = Family<MESH_PIPES>;

pub(super) fn blend_pipelines(
    device: &wgpu::Device,
    src: &MeshSource,
    samples: u32,
    format: wgpu::TextureFormat,
    opaque: bool,
) -> BlendPipes {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("trino-tnl (linear blend)"),
        source: wgpu::ShaderSource::Wgsl(super::blend::twin(MESH_WGSL).into()),
    });
    let (device, src) = (device.clone(), src.clone());
    let water = OnceLock::new();
    Family::new(move |i| {
        let water = water
            .get_or_init(|| WaterSource::new(&device, &src, samples, |s| super::blend::twin(&s)));
        indexed_pipeline(&device, i, &src, &shader, water, samples, format)
    })
    .only(|i| opaque || pipe_kind(i).0 != MeshPass::Opaque)
}

/// The water's module and layout for a sample count.
struct WaterSource {
    shader: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
}

impl WaterSource {
    /// Its group 3 binds the depth copy as the scene's own (multisampled
    /// with MSAA, a float texture on WebGL2). `with`: the source's last
    /// change.
    fn new(
        device: &wgpu::Device,
        src: &MeshSource,
        samples: u32,
        with: impl Fn(String) -> String,
    ) -> WaterSource {
        let ms = samples > 1;
        let webgl2 = src.webgl2 && !ms;
        let source = if ms {
            MESH_WATER_WGSL.replace("texture_depth_2d", "texture_depth_multisampled_2d")
        } else if webgl2 {
            super::depth_as_float(MESH_WATER_WGSL)
        } else {
            MESH_WATER_WGSL.to_string()
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("trino-tnl-water"),
            source: wgpu::ShaderSource::Wgsl(with(source).into()),
        });
        let water_bgl = super::water_bgl(device, ms, webgl2);
        let [g0, g1, g2] = &src.groups;
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-tnl-water-layout"),
            bind_group_layouts: &[Some(g0), Some(g1), Some(g2), Some(&water_bgl)],
            immediate_size: 0,
        });
        WaterSource { shader, layout }
    }
}

/// The pipeline of [`pipe_index`] `i` from these modules.
fn indexed_pipeline(
    device: &wgpu::Device,
    i: usize,
    src: &MeshSource,
    shader: &wgpu::ShaderModule,
    water: &WaterSource,
    samples: u32,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let (pass, _, lit, cut) = pipe_kind(i);
    let (module, layout, vs, fs) = match (pass, lit, cut) {
        (MeshPass::Water, _, _) => (
            &water.shader,
            &water.layout,
            "vs_mesh_water",
            "fs_mesh_water",
        ),
        (MeshPass::Multiply, false, _) => (shader, &src.layout, "vs_mesh", "fs_mesh_mul"),
        (MeshPass::Multiply, true, _) => {
            (shader, &src.lit_layout, "vs_mesh_lit", "fs_mesh_lit_mul")
        }
        (_, false, false) => (shader, &src.layout, "vs_mesh", "fs_mesh"),
        (_, true, false) => (shader, &src.lit_layout, "vs_mesh_lit", "fs_mesh_lit"),
        (_, false, true) => (shader, &src.layout, "vs_mesh", "fs_mesh_cut"),
        (_, true, true) => (shader, &src.lit_layout, "vs_mesh_lit", "fs_mesh_lit_cut"),
    };
    mesh_pipeline(device, i, (module, layout, vs, fs), samples, format)
}

/// Pipelines of the linear tier: every lit one of [`pipe_index`].
pub(super) const LINEAR_MESH_PIPES: usize = 10;

const LINEAR_PIPES: [usize; LINEAR_MESH_PIPES] = [2, 3, 6, 7, 10, 11, 16, 17, 20, 21];

/// Where a lit [`pipe_index`] is among the linear tier's.
pub(super) fn linear_slot(pipe: usize) -> usize {
    LINEAR_PIPES.iter().position(|p| *p == pipe).unwrap_or(0)
}

/// The linear tier's pipelines (`linear.rs`), in [`linear_slot`] order,
/// each built at its first use.
pub(super) fn linear_pipelines(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    samples: u32,
    format: wgpu::TextureFormat,
) -> Family<LINEAR_MESH_PIPES> {
    let (device, layout, shader) = (device.clone(), layout.clone(), shader.clone());
    Family::new(move |slot| {
        let i = LINEAR_PIPES[slot];
        let (pass, _, _, cut) = pipe_kind(i);
        let fs = if pass == MeshPass::Multiply {
            "fs_linear_mul"
        } else if cut {
            "fs_linear_cut"
        } else {
            "fs_linear"
        };
        mesh_pipeline(
            &device,
            i,
            (&shader, &layout, "vs_mesh_linear", fs),
            samples,
            format,
        )
    })
}

/// The pipelines of the draws with maps (`surface.rs`), in [`linear_slot`]
/// order: the lit or the linear ones' with other modules. `fs`: as it is,
/// cut, multiplied.
pub(super) fn surface_pipelines(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    // `deep`: the entries the opaque passes take instead, writing depth.
    (vs, fs, deep): (&'static str, [&'static str; 3], Option<[&'static str; 2]>),
    samples: u32,
    format: wgpu::TextureFormat,
    // A palette's draws read their stream in slot 2; `all`: every pass but
    // the multiplied one takes `deep`.
    (palette, all): (bool, bool),
) -> Family<LINEAR_MESH_PIPES> {
    let (device, layout, shader) = (device.clone(), layout.clone(), shader.clone());
    let third = if palette { Third::Palette } else { Third::None };
    Family::new(move |slot| {
        let i = LINEAR_PIPES[slot];
        let (pass, _, _, cut) = pipe_kind(i);
        let opaque = match deep {
            Some(deep) if pass == MeshPass::Opaque || all => deep,
            _ => [fs[0], fs[1]],
        };
        let fs = if pass == MeshPass::Multiply {
            fs[2]
        } else if cut {
            opaque[1]
        } else {
            opaque[0]
        };
        let entries = (&shader, &layout, vs, fs);
        mesh_pipeline_impl(&device, i, entries, samples, format, third)
    })
}

/// The toon ramp pipelines (`toon.rs`), in [`linear_slot`] order, reading
/// per-vertex toon attributes from vertex buffer slot 2 (`@location(15)`).
pub(super) fn toon_pipelines(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    (vs, fs_entries): (&str, [&str; 3]),
    samples: u32,
    format: wgpu::TextureFormat,
) -> Family<LINEAR_MESH_PIPES> {
    let (device, layout, shader) = (device.clone(), layout.clone(), shader.clone());
    let vs = vs.to_string();
    let fs_entries = fs_entries.map(str::to_string);
    Family::new(move |slot| {
        let i = LINEAR_PIPES[slot];
        let (pass, _, _, cut) = pipe_kind(i);
        let fs = if pass == MeshPass::Multiply {
            &fs_entries[2]
        } else if cut {
            &fs_entries[1]
        } else {
            &fs_entries[0]
        };
        mesh_pipeline_impl(
            &device,
            i,
            (&shader, &layout, &vs, fs),
            samples,
            format,
            Third::Toon,
        )
    })
}

/// The inverted-hull outline pipeline (`toon_outline.wgsl`, issue #400, ADR
/// 0115): back faces only (`cull_mode: Front`), pushed along skinned smooth
/// normals from vertex buffer slot 2, opaque depth-tested (`Less`), unlit +
/// fog. Uses 10 attribute locations (`0..=9`) so WebGL2's 16-attribute limit
/// holds with room to spare.
pub(super) fn outline_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    samples: u32,
    format: wgpu::TextureFormat,
) -> Family<1> {
    let (device, layout, shader) = (device.clone(), layout.clone(), shader.clone());
    Family::new(move |_| {
        let vertex_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: std::mem::offset_of!(MeshVertex, pos) as u64,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: std::mem::offset_of!(MeshVertex, normal) as u64,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint8x4,
                offset: std::mem::offset_of!(MeshVertex, skin) as u64,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint8x4,
                offset: std::mem::offset_of!(MeshVertex, skin2) as u64,
                shader_location: 3,
            },
        ];
        let instance_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: std::mem::offset_of!(GpuInstance, model_view) as u64,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: std::mem::offset_of!(GpuInstance, model_view) as u64 + 16,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: std::mem::offset_of!(GpuInstance, model_view) as u64 + 32,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32x4,
                offset: std::mem::offset_of!(GpuInstance, misc) as u64,
                shader_location: 7,
            },
        ];
        let toon_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Snorm8x4,
                offset: std::mem::offset_of!(super::toon::ToonVertex, smooth) as u64,
                shader_location: 8,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint8x4,
                offset: std::mem::offset_of!(super::toon::ToonVertex, attrs) as u64,
                shader_location: 9,
            },
        ];
        let buffers = [
            wgpu::VertexBufferLayout {
                array_stride: MESH_VERTEX_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attrs,
            },
            wgpu::VertexBufferLayout {
                array_stride: INSTANCE_STRIDE,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &instance_attrs,
            },
            wgpu::VertexBufferLayout {
                array_stride: super::toon::TOON_VERTEX_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &toon_attrs,
            },
        ];
        crate::renderer::pipes::render(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-toon-outline-pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_outline"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_outline"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    front_face: wgpu::FrontFace::Cw,
                    cull_mode: Some(wgpu::Face::Front),
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            },
        )
    })
}

/// The pipeline [`pipe_index`] `i` over the mesh and instance streams with
/// these shaders.
pub(super) fn mesh_pipeline(
    device: &wgpu::Device,
    i: usize,
    (module, layout, vs, fs): (&wgpu::ShaderModule, &wgpu::PipelineLayout, &str, &str),
    samples: u32,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let entries = (module, layout, vs, fs);
    mesh_pipeline_impl(device, i, entries, samples, format, Third::None)
}

/// The vertex stream in slot 2, read at location 15.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Third {
    None,
    Toon,
    Palette,
}

const VERTEX_ATTRS: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
    0 => Float32x3,
    1 => Float32x3,
    2 => Float32x3,
    3 => Uint8x4,
    4 => Float32x2,
    5 => Uint8x4,
    6 => Uint8x4,
];
const INSTANCE_ATTRS: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
    7 => Float32x4,
    8 => Float32x4,
    9 => Float32x4,
    10 => Float32x4,
    11 => Float32x4,
    12 => Float32x4,
    13 => Uint32x4,
    14 => Uint32x4,
];
/// The same without `misc`, which a view reads from a buffer of its own.
const VIEW_INSTANCE_ATTRS: [wgpu::VertexAttribute; 7] = {
    let [a, b, c, d, e, f, _, palette] = INSTANCE_ATTRS;
    [a, b, c, d, e, f, palette]
};
const VIEW_MISC_ATTRS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![13 => Uint32x4];

/// The mesh and instance streams.
const MESH_BUFFERS: [wgpu::VertexBufferLayout<'static>; 2] = [
    wgpu::VertexBufferLayout {
        array_stride: MESH_VERTEX_STRIDE,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRS,
    },
    wgpu::VertexBufferLayout {
        array_stride: INSTANCE_STRIDE,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_ATTRS,
    },
];

/// The debug views': `misc` comes from [`GpuTnl::view_tags`]. No location
/// past the instances' own is taken: 15, WebGL2's last, is free for a stream
/// of the mesh's.
pub(super) const VIEW_BUFFERS: [wgpu::VertexBufferLayout<'static>; 3] = {
    let [vertices, _] = MESH_BUFFERS;
    let instances = wgpu::VertexBufferLayout {
        array_stride: INSTANCE_STRIDE,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &VIEW_INSTANCE_ATTRS,
    };
    let misc = wgpu::VertexBufferLayout {
        array_stride: 16,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &VIEW_MISC_ATTRS,
    };
    [vertices, instances, misc]
};

/// [`VIEW_BUFFERS`] and a palette mesh's stream, at location 15.
pub(super) fn view_palette_buffers() -> [wgpu::VertexBufferLayout<'static>; 4] {
    let [vertices, instances, misc] = VIEW_BUFFERS;
    let surfaces = wgpu::VertexBufferLayout {
        array_stride: super::palette::SURF_VERTEX_STRIDE,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![15 => Uint32x2],
    };
    [vertices, instances, misc, surfaces]
}

/// Front faces are counter-clockwise in the engine's Y-down screen space
/// (`tessellate_with`'s positive area), which is clockwise in Y-up clip space.
pub(super) fn primitive(faces: Faces) -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        front_face: wgpu::FrontFace::Cw,
        cull_mode: match faces {
            Faces::Front => Some(wgpu::Face::Back),
            Faces::Back => Some(wgpu::Face::Front),
            Faces::Both => None,
        },
        ..Default::default()
    }
}

fn mesh_pipeline_impl(
    device: &wgpu::Device,
    i: usize,
    (module, layout, vs, fs): (&wgpu::ShaderModule, &wgpu::PipelineLayout, &str, &str),
    samples: u32,
    format: wgpu::TextureFormat,
    third: Third,
) -> wgpu::RenderPipeline {
    let (pass, faces, lit, _) = pipe_kind(i);
    let toon_attrs = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Uint8x4,
        offset: 4,
        shader_location: 15,
    }];
    let buffers_2 = MESH_BUFFERS;
    let [vertices, instances] = MESH_BUFFERS;
    let surf_attrs = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Uint32x2,
        offset: 0,
        shader_location: 15,
    }];
    let (stride, attributes) = match third {
        Third::Palette => (super::palette::SURF_VERTEX_STRIDE, &surf_attrs),
        _ => (super::toon::TOON_VERTEX_STRIDE, &toon_attrs),
    };
    let buffers_3 = [
        vertices,
        instances,
        wgpu::VertexBufferLayout {
            array_stride: stride,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes,
        },
    ];
    let buffers: &[wgpu::VertexBufferLayout<'_>] = match third {
        Third::None => &buffers_2,
        _ => &buffers_3,
    };
    crate::renderer::pipes::render(
        device,
        wgpu::RenderPipelineDescriptor {
            label: Some(match pass {
                MeshPass::Opaque if lit => "trino-tnl-lit-pipeline",
                MeshPass::Opaque => "trino-tnl-pipeline",
                MeshPass::Blend => "trino-tnl-blend-pipeline",
                MeshPass::Add => "trino-tnl-add-pipeline",
                MeshPass::Multiply => "trino-tnl-multiply-pipeline",
                MeshPass::Water => "trino-tnl-water-pipeline",
            }),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some(vs),
                compilation_options: Default::default(),
                buffers,
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some(fs),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(match pass {
                        MeshPass::Add => super::ADDITIVE,
                        MeshPass::Multiply => super::MULTIPLY,
                        _ => wgpu::BlendState::ALPHA_BLENDING,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: primitive(faces),
            // What blends (sorted copies, water) is tested
            // against the depth but never writes it: what is drawn
            // after it and lies behind it still shows.
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(pass == MeshPass::Opaque),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shared only where the face isn't read, the bytes are fewer and no
    /// index is 65,535: WebGL2 restarts the strip there, lists included.
    #[test]
    fn vertices_are_shared_below_the_restart_index() {
        let p = ModelParams::DEFAULT;
        let flat = ModelParams {
            shading: Shading::Flat,
            ..p
        };
        assert!(shares_vertices(0xFFFF, 300_000, &p));
        assert!(!shares_vertices(0x1_0000, 300_000, &p), "a restart index");
        assert!(!shares_vertices(4, 6, &flat), "a face of its own");
        assert!(shares_vertices(4, 6, &p));
        assert!(!shares_vertices(6, 6, &p), "nothing is shared");
    }

    /// The game's order first, then solid before holes, then near to far.
    #[test]
    fn opaque_draws_go_by_order_then_holes_then_distance() {
        let rank = |params: ModelParams, cutout, depth| {
            opaque_rank(order_rank(&params), cutout, depth, true)
        };
        let p = ModelParams::DEFAULT;
        let sky = p.with_order(7);
        let queue = [
            rank(p.with_order(-1), true, 100.0),
            rank(p, false, 3.0),
            rank(p, false, 100.0),
            rank(p, true, 3.0),
            rank(p, true, 100.0),
            rank(sky, false, 3.0),
        ];
        assert!(queue.is_sorted_by(|a, b| a < b), "{queue:?}");
        assert_eq!(rank(p, false, 9.0), rank(p, false, 15.0), "state decides");
    }

    /// A band is an octave of depth, whatever the world's scale.
    #[test]
    fn a_band_is_an_octave() {
        assert_eq!(band(8.0), band(15.9));
        assert_eq!(band(16.0), band(8.0) + 1);
        assert_eq!(band(64.0), band(8.0) + 3);
        assert_eq!(band(8.0 / 64.0), band(12.0 / 64.0));
        assert!(band(0.05) < band(1.0) && band(0.0) == 0);
        assert!(band(f32::INFINITY) > band(1e30));
    }

    /// A dynamic mesh's vertices are shared where nothing asks for three a
    /// triangle, and never up to the index WebGL2 reads as a restart.
    #[test]
    fn a_shared_vertex_needs_a_draw_that_allows_it() {
        let p = ModelParams::DEFAULT;
        assert!(shares_vertices(4, 6, &p));
        assert!(!shares_vertices(6, 6, &p), "no smaller");
        assert!(!shares_vertices(1000, 6, &p), "vertices nothing draws");
        assert!(shares_vertices(0xFFFF, 0x60000, &p));
        assert!(!shares_vertices(0x10000, 0x60000, &p), "index 0xFFFF");
        for shading in [Shading::Flat, Shading::Unlit] {
            let shared = shares_vertices(4, 6, &ModelParams { shading, ..p });
            assert_eq!(shared, shading != Shading::Flat, "{shading:?}");
        }
        let flags = trino_core::DrawFlags::DECAL;
        assert!(!shares_vertices(4, 6, &ModelParams { flags, ..p }));
    }

    #[test]
    fn compressed_alpha_is_found() {
        use super::super::CompressedFormat as F;
        // BC1: four-color blocks are opaque; a three-color one using
        // index 3 is not.
        let four = [0xFF, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF];
        assert!(!bc_alpha(F::Bc1, &four));
        let three = [0x00, 0x00, 0xFF, 0xFF, 0x03, 0x00, 0x00, 0x00];
        assert!(bc_alpha(F::Bc1, &three));
        let three_unused = [0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00];
        assert!(!bc_alpha(F::Bc1, &three_unused));
        // BC3: endpoints 255 everywhere vs one texel at a1 = 0.
        let mut solid = [0u8; 16];
        solid[0] = 255;
        solid[1] = 255;
        assert!(!bc_alpha(F::Bc3, &solid));
        let mut holed = solid;
        holed[1] = 0;
        holed[2] = 1; // texel 0 takes a1
        assert!(bc_alpha(F::Bc3, &holed));
        // BC7: mode 1 (no alpha) and mode 6 with alpha endpoints 255 are
        // opaque; mode 6 with a lower endpoint and mode 5 are not.
        assert!(!bc_alpha(F::Bc7, &[0b10; 16]));
        let mut m6 = 1u128 << 6;
        m6 |= 0x7F << 49 | 0x7F << 56 | 1 << 63 | 1 << 64;
        assert!(!bc_alpha(F::Bc7, &m6.to_le_bytes()));
        let low = m6 & !(1u128 << 63);
        assert!(bc_alpha(F::Bc7, &low.to_le_bytes()));
        assert!(bc_alpha(F::Bc7, &(1u128 << 5).to_le_bytes()));
    }

    /// A mask (every alpha near 0 or 255) is cut on the GPU; a half
    /// transparent texel makes the texture blend. BC1's one-bit alpha is a
    /// mask; BC3's texels are read as they decode.
    #[test]
    fn alpha_masks_are_told_from_blends() {
        use super::super::CompressedFormat as F;
        use super::super::SpriteAlpha as A;
        assert_eq!(A::of_values([255, 255]), A::Opaque);
        assert_eq!(A::of_values([0, 255, 255]), A::Cutout);
        assert_eq!(A::of_values([3, 250, 16, 239]), A::Cutout);
        assert_eq!(A::of_values([0, 255, 17]), A::Blend);
        assert_eq!(A::of_values([128]), A::Blend);
        assert_eq!(A::of_rgba(&[9, 9, 9, 255, 9, 9, 9, 0]), A::Cutout);
        let opaque_bc1 = [0xFF, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF];
        assert_eq!(bc_alpha_class(F::Bc1, &opaque_bc1), A::Opaque);
        let holed_bc1 = [0x00, 0x00, 0xFF, 0xFF, 0x03, 0x00, 0x00, 0x00];
        assert_eq!(bc_alpha_class(F::Bc1, &holed_bc1), A::Cutout);
        // BC3: a0 = 255, a1 = 0 (eight-value table): texel 0 at a1 is a
        // mask; at index 4 (between them) it blends.
        let mut bc3 = [0u8; 16];
        bc3[0] = 255;
        assert_eq!(bc_alpha_class(F::Bc3, &bc3), A::Opaque);
        bc3[2] = 1;
        assert_eq!(bc_alpha_class(F::Bc3, &bc3), A::Cutout);
        bc3[2] = 4;
        assert_eq!(bc_alpha_class(F::Bc3, &bc3), A::Blend);
        // BC7 can't be read cheaply: any alpha blends.
        assert_eq!(
            bc_alpha_class(F::Bc7, &(1u128 << 5).to_le_bytes()),
            A::Blend
        );
        assert_eq!(bc_alpha_class(F::Etc2Rgb8, &[]), A::Opaque);
    }

    #[test]
    fn pipeline_indices_cover_the_set() {
        // Every index names a kind that maps back to it: no gap, no alias.
        for i in 0..MESH_PIPES {
            let (pass, faces, lit, cut) = pipe_kind(i);
            assert_eq!(pipe_index(pass, faces, lit, cut), i);
        }
        // The opaque ones kept #153's indices.
        assert_eq!(pipe_index(MeshPass::Opaque, Faces::Both, true, true), 7);
        assert_eq!(pipe_index(MeshPass::Blend, Faces::Back, true, false), 11);
        assert_eq!(pipe_index(MeshPass::Water, Faces::Both, false, false), 13);
        assert_eq!(pipe_index(MeshPass::Add, Faces::Both, true, false), 17);
    }

    #[test]
    fn layouts_match_the_shader() {
        // MeshIn: 3 + 3 + 3 floats, 4 bytes, 2 floats, 4 bytes, 4 bytes.
        assert_eq!(MESH_VERTEX_STRIDE, 56);
        // InstIn: two 3x4 matrices and two uvec4.
        assert_eq!(INSTANCE_STRIDE, 128);
        // Ten vec4f: #181 added the ground, the rim and the eye.
        assert_eq!(core::mem::size_of::<MeshCtx>(), 272);
        assert_eq!(core::mem::size_of::<JointBlock>(), 6144);
        assert_eq!(identity_rows()[..], Mat34::IDENTITY.m[..]);
    }
}
