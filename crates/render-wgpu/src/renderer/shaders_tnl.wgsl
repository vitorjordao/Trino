// GPU vertex T&L (issue #51, ADR 0016): the PC native profile's draws that
// `trino_core::render3d::pc_gpu_check` accepts. The vertex stage does what
// the CPU path (`tessellate_with`) does per vertex — model-view transform,
// rigid joints and smooth skinning, Gouraud / Flat / Unlit against the
// directional light and the ambient floor, palette slots, tint, emissive,
// fog — and the fragment stage adds the texture with its detail layer,
// like `fs_tri`. The hardware clips (near plane included: clip z is
// `view z - NEAR`, so depth is the CPU path's `1 - NEAR / z`) and culls.
// Layouts: gpu_tnl.rs (`MeshVertex`, `GpuInstance`, `MeshCtx`).
//
// The modules (gpu_tnl.rs): this file plus `shaders_tnl_lit.wgsl` (the
// plain, cutout, lit and translucent pipelines), and this file plus
// `water.wgsl` and `shaders_tnl_water.wgsl` (the water pipelines); each
// binds its own group 3.

struct Globals {
    screen: vec2<f32>,
    look: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> globals: Globals;

// The draw's texture and detail layer (white when it has none): the same
// group as the screen-space triangle pass.
@group(1) @binding(0) var t_sprite: texture_2d<f32>;
@group(1) @binding(1) var s_sprite: sampler;
@group(1) @binding(2) var t_detail: texture_2d<f32>;
@group(1) @binding(3) var s_detail: sampler;

// What `TnlContext` derives from the camera, the light and the screen.
struct MeshCtx {
    // x: 2 * focal / width, y: 2 * focal / height, z: the near plane,
    // w: focal, in pixels.
    proj: vec4<f32>,
    // xyz: the normalized direction the light travels; w: ambient.
    sun: vec4<f32>,
    // rgb: the light color as 0..1 factors; w: 1 when both colors are
    // white (the single-intensity path).
    sun_color: vec4<f32>,
    // rgb: the ambient color as 0..1 factors.
    ambient: vec4<f32>,
    // rgb: the fog color, 0..255; w: 1 when fog is on.
    fog_color: vec4<f32>,
    // x: fog near, y: fog far.
    fog_range: vec4<f32>,
    // xyz: the world's up axis in view space (the view matrix's second
    // column): a water vertex lifted by h in the world moves h * view_up.
    view_up: vec4<f32>,
    // rgb: the two-color ambient's ground (the sky's color without one);
    // w: 1 when the light has a ground or a rim.
    ground: vec4<f32>,
    // rgb: the rim's color x strength; w: 1 when it is on.
    rim: vec4<f32>,
    // xyz: the camera in world space.
    eye: vec4<f32>,
    // xyz: the world's x and z axes in view space, beside `view_up`.
    view_x: vec4<f32>,
    view_z: vec4<f32>,
    // The wind (`trino_core::wind::WindFrame::rows`): xy direction, z
    // strength, w gust.
    wind: vec4<f32>,
    // xy: how far the gusts have travelled, in cells; z: cells per metre; w:
    // flutter.
    gusts: vec4<f32>,
    // x: the flutter's clock, turns.
    wind_clock: vec4<f32>,
    // xyz: the view's image of the world's origin; w: 1 for kept plants,
    // whose instances hold no model-view matrix (their misc.y is the rank).
    origin: vec4<f32>,
    // Kept plants' thinning (`FoliageView`): near, far, thin, density.
    thin: vec4<f32>,
};

@group(2) @binding(0) var<uniform> ctx: MeshCtx;

// A draw's joint matrices in model space (`Mesh::pose`): up to 128 joints,
// three rows each (issue #178). A draw writes only its own joints' rows.
struct Joints {
    rows: array<vec4<f32>, 384>,
};

@group(2) @binding(1) var<uniform> joints: Joints;

struct MeshIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // The triangle's model-space `(p1 - p0) x (p2 - p0)` (flat shading).
    @location(2) face: vec3<f32>,
    @location(3) color: vec4<u32>,
    @location(4) uv: vec2<f32>,
    // x: joint, y: second joint (smooth skinning), z: color slot, w: third
    // joint (`SKW4`).
    @location(5) skin: vec4<u32>,
    // x: fourth joint (`SKW4`); y, z, w: the second, third and fourth
    // joints' weights in 1/255 (`SKW2`: only y; all 0 = the first joint
    // alone).
    @location(6) skin2: vec4<u32>,
};

struct InstIn {
    // The model matrix and model-view matrix, rows.
    @location(7) m0: vec4<f32>,
    @location(8) m1: vec4<f32>,
    @location(9) m2: vec4<f32>,
    @location(10) mv0: vec4<f32>,
    @location(11) mv1: vec4<f32>,
    @location(12) mv2: vec4<f32>,
    // x: tint (RGBA8 packed), y: emissive (RGB8, its strength in 1/16 in
    // the top byte), z: flags, w: the detail layer's UV scale (f32 bits,
    // 0 = none; a power of two), the shape flags in its empty mantissa (the
    // share of a change of detail too, and in the sign which level) and
    // the texture scroll's u in the low 16 bits, in 1/65536 of a repeat.
    @location(13) misc: vec4<u32>,
    // The palette's four colors (RGB8 packed; white = unchanged). The top
    // byte of x is the draw's metal, those of y and z the scroll's v.
    @location(14) palette: vec4<u32>,
};

// Flags (`GpuInstance::misc.z`).
const SHADING_MASK: u32 = 3u;
const SHADING_FLAT: u32 = 1u;
const SHADING_UNLIT: u32 = 2u;
const FLAG_AFFINE: u32 = 4u;
const FLAG_SKINNED: u32 = 8u;
// Four weights per vertex (`SKW4`).
const FLAG_WEIGHTS4: u32 = 32u;
// The emissive's strength 1 (`EmissiveStrength::ONE`).
const STRENGTH_ONE: u32 = 16u;
// The vertex colors weigh the draw's surface layers
// (`SurfaceLayers::vertex_weights`) and tint nothing.
const FLAG_PAINTED: u32 = 64u;
// Their alpha is no opacity (a painted liquid, `LiquidVertex`).
const FLAG_WHOLE: u32 = 1073741824u;
// The draw rides its liquid's swell (`liquid_lift`).
const FLAG_SWELL: u32 = 2147483648u;
// The draw lies on another surface: `surface::decal_z` for this target.
const FLAG_DECAL: u32 = 128u;
// `GpuInstance::misc.w`, laid out as `gpu_tnl.rs` says: 0..15 the scroll's
// u; the matrix scales unevenly or shears (`xform_normal`), the triangles are
// wound the other way, the fog takes the draw's alpha (`Blend::Multiply`);
// the share of a change of level in four bits and the sign; the detail
// layer's UV scale; how much the copy moves with the wind.
const FLAG_SKEWED: u32 = 65536u;
const FLAG_REWOUND: u32 = 131072u;
const FLAG_MULTIPLY: u32 = 262144u;
const SHARE_SHIFT: u32 = 19u;
const SHARE_HIGH_SHIFT: u32 = 31u;
const DETAIL_SHIFT: u32 = 23u;
const SWAY_SHIFT: u32 = 27u;
const FOUR_BITS: u32 = 15u;
// `Caps::depth_step` of the PC and the Web.
const DEPTH_STEP: f32 = 1.0 / 4194304.0;
// A weight byte's step (`Mesh::influences`' `1 / 255`).
const WEIGHT_STEP: f32 = 1.0 / 255.0;

struct MeshOut {
    @builtin(position) clip: vec4<f32>,
    // The fogged color, interpolated perspective-correctly (textured or
    // fogged draws: the CPU path splits those) or affinely (the rest: the
    // CPU path's w = 1 triangles). Affine is `(color * w) / w`, both
    // interpolated perspective-correctly: `@interpolate(linear)` loses
    // clipped triangles on Mesa's llvmpipe (CI's lavapipe).
    @location(0) color: vec4<f32>,
    @location(1) color_w: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) view_z: f32,
    // x: 1 = affine color, y: the detail layer's UV scale, z: what it leaves
    // out (`cut_out`).
    @location(4) @interpolate(flat) params: vec3<f32>,
    // What the vertex weighs the draw's layers with (white: nothing).
    @location(5) weights: vec3<f32>,
};

fn unpack(c: u32) -> vec4<u32> {
    return vec4<u32>(c & 255u, (c >> 8u) & 255u, (c >> 16u) & 255u, c >> 24u);
}

// What `cut_out` takes of a copy.
fn mesh_cut(inst: InstIn) -> u32 {
    let share = ((inst.misc.w >> SHARE_SHIFT) & FOUR_BITS)
        | ((inst.misc.w >> SHARE_HIGH_SHIFT) << 4u);
    return (inst.palette.w >> 24u) | (share << 8u);
}

fn xform_point(r0: vec4<f32>, r1: vec4<f32>, r2: vec4<f32>, p: vec3<f32>) -> vec3<f32> {
    let q = vec4<f32>(p, 1.0);
    return vec3<f32>(dot(r0, q), dot(r1, q), dot(r2, q));
}

fn xform_dir(r0: vec4<f32>, r1: vec4<f32>, r2: vec4<f32>, d: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(r0.xyz, d), dot(r1.xyz, d), dot(r2.xyz, d));
}

// `Mat34::transform_normal`: along the inverse transpose (the cofactors, by
// the determinant's sign), as long as `xform_dir` leaves it.
fn xform_normal(r0: vec4<f32>, r1: vec4<f32>, r2: vec4<f32>, n: vec3<f32>) -> vec3<f32> {
    let x = vec3<f32>(r0.x, r1.x, r2.x);
    let y = vec3<f32>(r0.y, r1.y, r2.y);
    let z = vec3<f32>(r0.z, r1.z, r2.z);
    let along = cross(y, z) * n.x + cross(z, x) * n.y + cross(x, y) * n.z;
    let moved = xform_dir(r0, r1, r2, n);
    let len2 = dot(along, along);
    if len2 <= 0.0 {
        return moved;
    }
    let k = sqrt(dot(moved, moved) / len2);
    return along * select(k, -k, dot(cross(x, y), z) < 0.0);
}

// Row `a` of a 3x4 product `A * B` (`Mat34::mul`), B's rows given.
fn mul_row(a: vec4<f32>, b0: vec4<f32>, b1: vec4<f32>, b2: vec4<f32>) -> vec4<f32> {
    return a.x * b0 + a.y * b1 + a.z * b2 + vec4<f32>(0.0, 0.0, 0.0, a.w);
}

// One joint's posed position and normal, in view and world space.
struct Posed {
    view: vec3<f32>,
    world: vec3<f32>,
    normal: vec3<f32>,
};

fn posed(j: u32, inst: InstIn, pos: vec3<f32>, n: vec3<f32>) -> Posed {
    let s0 = joints.rows[j * 3u];
    let s1 = joints.rows[j * 3u + 1u];
    let s2 = joints.rows[j * 3u + 2u];
    var out: Posed;
    out.view = xform_point(
        mul_row(inst.mv0, s0, s1, s2),
        mul_row(inst.mv1, s0, s1, s2),
        mul_row(inst.mv2, s0, s1, s2),
        pos,
    );
    let w0 = mul_row(inst.m0, s0, s1, s2);
    let w1 = mul_row(inst.m1, s0, s1, s2);
    let w2 = mul_row(inst.m2, s0, s1, s2);
    out.world = xform_point(w0, w1, w2, pos);
    if (inst.misc.w & FLAG_SKEWED) != 0u {
        out.normal = xform_normal(w0, w1, w2, n);
    } else {
        out.normal = xform_dir(w0, w1, w2, n);
    }
    return out;
}

// The wind's sway (issue #374): `trino_core::wind::WindFrame`, the CPU
// reference, names each of these.

// `lattice`: a value 0..1 per point of the gust field.
fn sway_lattice(i: vec2<i32>) -> f32 {
    var h = (bitcast<u32>(i.x) * 0x8DA6B343u) ^ (bitcast<u32>(i.y) * 0xD8163841u);
    h = (h ^ (h >> 13u)) * 0x5BD1E995u;
    h = h ^ (h >> 15u);
    return f32(h & 0xFFFFu) / 65535.0;
}

// `WindFrame::gust_at`.
fn sway_gust(at: vec2<f32>) -> f32 {
    let q = at * ctx.gusts.z - ctx.gusts.xy;
    let cell = floor(q);
    let i = vec2<i32>(cell);
    let t = q - cell;
    let s = t * t * (3.0 - 2.0 * t);
    let a = sway_lattice(i);
    let b = sway_lattice(i + vec2<i32>(1, 0));
    let c = sway_lattice(i + vec2<i32>(0, 1));
    let d = sway_lattice(i + vec2<i32>(1, 1));
    let near = a + (b - a) * s.x;
    let far = c + (d - c) * s.x;
    return 1.0 + ctx.wind.w * (2.0 * (near + (far - near) * s.y) - 1.0);
}

// `water::sin_turns`.
fn sway_sin(t: f32) -> f32 {
    let u = 2.0 * fract(t + 0.5) - 1.0;
    let y = 4.0 * u * (1.0 - abs(u));
    return 0.225 * (y * abs(y) - y) + y;
}

// `WindFrame::sway_leaf`: how far the world point `p` of a plant rooted at
// `root` moves, by a response of 0..1. `leaf`: 0, or the model's flutter
// mask plus one.
fn sway_offset(root: vec3<f32>, p: vec3<f32>, r: f32, leaf: u32) -> vec3<f32> {
    let h = max(p.y - root.y, 0.0);
    let lean = ctx.wind.z * sway_gust(root.xz) * r * (h * h / (h + 0.5));
    let painted = f32(max(leaf, 1u) - 1u) / 254.0;
    let mask = select(min(h / 0.25, 1.0), painted, leaf != 0u);
    let shake = ctx.gusts.w * mask * r
        * sway_sin(ctx.wind_clock.x + p.x * 1.7 + p.y * 0.9 + p.z * 1.3);
    let d = ctx.wind.xy * lean;
    var drop = 0.0;
    if h > 0.0 {
        drop = min(dot(d, d) / (2.0 * h), h * 0.5);
    }
    return vec3<f32>(d.x - ctx.wind.y * shake, shake * 0.5 - drop, d.y + ctx.wind.x * shake);
}

// What both vertex stages compute: the plain stage's output and, for the
// per-pixel lit stage, the vertex's surface (`SurfaceVert`: world
// position, world normal, the color lighting multiplies).
struct MeshVert {
    out: MeshOut,
    // The view-space position (`out.clip` is projected from it).
    view: vec3<f32>,
    world: vec3<f32>,
    normal: vec3<f32>,
    base: vec4<f32>,
    // The vertex color after its palette entry, before tint and light
    // (0..1, encoded): the linear tier's albedo.
    raw: vec3<f32>,
    // What the vertex weighs the draw's layers with, and a painted liquid's
    // cut.
    weights: vec4<f32>,
    // The normal's squared length before it was normalized.
    normal_len2: f32,
};

// `FoliageView::plant` for kept plants, `d` metres from the eye: how much
// wider, and the size (0 hides it). `trino_core::foliage`'s constants.
const RANK_BAND: f32 = 16.0;
const MAX_WIDEN: f32 = 2.0;

fn plant_size(d: f32, rank: f32) -> vec2<f32> {
    let near = ctx.thin.x;
    let far = ctx.thin.y;
    if d >= far {
        return vec2<f32>(1.0, 0.0);
    }
    let t = clamp((d - near) / max(far - near, 1e-3), 0.0, 1.0);
    let falloff = 1.0 + (ctx.thin.z - 1.0) * t;
    let keep = clamp(ctx.thin.w * falloff, 0.0, 1.0);
    let presence = (keep * (256.0 + RANK_BAND) - rank) / RANK_BAND;
    let end = (far - d) / max(far / 6.0, 1e-3);
    let size = max(min(presence, 1.0) * min(end, 1.0), 0.0);
    var widen = 1.0;
    if falloff < 1.0 / (MAX_WIDEN * MAX_WIDEN) {
        widen = MAX_WIDEN;
    } else if falloff < 1.0 {
        widen = inverseSqrt(falloff);
    }
    return vec2<f32>(widen, size);
}

// The copy's emissive: RGB and its strength in 1/16. (A kept plant glows
// not: its misc.y is its rank.)
fn glow_of(inst: InstIn) -> vec4<u32> {
    return select(unpack(inst.misc.y), vec4<u32>(0u, 0u, 0u, STRENGTH_ONE), ctx.origin.w > 0.5);
}

@vertex
fn vs_mesh(v: MeshIn, inst: InstIn) -> MeshOut {
    return mesh_vertex(v, inst).out;
}

fn mesh_vertex(v: MeshIn, inst: InstIn) -> MeshVert {
    let flags = inst.misc.z;
    let shading = flags & SHADING_MASK;
    var p: vec3<f32>;
    var world: vec3<f32>;
    var n: vec3<f32>;
    var hidden = false;
    if (flags & FLAG_SKINNED) != 0u {
        let a = posed(v.skin.x, inst, v.pos, v.normal);
        let b = posed(v.skin.y, inst, v.pos, v.normal);
        if (flags & FLAG_WEIGHTS4) != 0u {
            // Four weights (`skin_wide_point`): the joints' positions summed
            // by weight; the first joint's is what the others leave of 255.
            let c = posed(v.skin.w, inst, v.pos, v.normal);
            let d = posed(v.skin2.x, inst, v.pos, v.normal);
            let w0 = f32(255u - v.skin2.y - v.skin2.z - v.skin2.w) * WEIGHT_STEP;
            let w1 = f32(v.skin2.y) * WEIGHT_STEP;
            let w2 = f32(v.skin2.z) * WEIGHT_STEP;
            let w3 = f32(v.skin2.w) * WEIGHT_STEP;
            p = a.view * w0 + b.view * w1 + c.view * w2 + d.view * w3;
            world = a.world * w0 + b.world * w1 + c.world * w2 + d.world * w3;
            n = a.normal * w0 + b.normal * w1 + c.normal * w2 + d.normal * w3;
        } else {
            // Rigid joints, and the second joint blended in by its weight
            // (0 = exactly the first: `p + (p2 - p) * 0`).
            let w = f32(v.skin2.y) * WEIGHT_STEP;
            p = a.view + (b.view - a.view) * w;
            world = a.world + (b.world - a.world) * w;
            n = a.normal + (b.normal - a.normal) * w;
        }
    } else {
        var pos = v.pos;
        var normal = v.normal;
        let plant = ctx.origin.w > 0.5;
        if plant {
            // Thinned and widened by its own distance (`FoliageView::plant`).
            let root = vec3<f32>(inst.m0.w, inst.m1.w, inst.m2.w);
            let eye = vec3<f32>(ctx.view_x.w, ctx.view_up.w, ctx.view_z.w);
            let s = plant_size(length(root - eye), f32(inst.misc.y));
            hidden = s.y <= 0.0;
            let size = vec3<f32>(s.x * s.y, s.y, s.x * s.y);
            pos = pos * size;
            normal = normal / max(size, vec3<f32>(1e-6));
        }
        world = xform_point(inst.m0, inst.m1, inst.m2, pos);
        if plant {
            p = world.x * ctx.view_x.xyz + world.y * ctx.view_up.xyz
                + world.z * ctx.view_z.xyz + ctx.origin.xyz;
        } else {
            p = xform_point(inst.mv0, inst.mv1, inst.mv2, pos);
        }
        if (inst.misc.w & FLAG_SKEWED) != 0u {
            n = xform_normal(inst.m0, inst.m1, inst.m2, normal);
        } else {
            n = xform_dir(inst.m0, inst.m1, inst.m2, normal);
        }
        if (flags & FLAG_SWELL) != 0u {
            // A liquid's swell, up in the world.
            // (Only a painted liquid is whole: red is its foam.)
            let foam = select(0.0, f32(v.color.r) / 255.0, (flags & FLAG_WHOLE) != 0u);
            let h = liquid_lift(world, normalize(n), foam);
            world.y += h;
            p += h * ctx.view_up.xyz;
        }
        let sway = (inst.misc.w >> SWAY_SHIFT) & FOUR_BITS;
        if sway != 0u {
            let root = vec3<f32>(inst.m0.w, inst.m1.w, inst.m2.w);
            let d = sway_offset(root, world, f32(sway) / f32(FOUR_BITS), v.skin2.x);
            world += d;
            p += d.x * ctx.view_x.xyz + d.y * ctx.view_up.xyz + d.z * ctx.view_z.xyz;
        }
    }
    if shading == SHADING_FLAT {
        // The world-space face normal: (M a) x (M b) = cof(M) (a x b), with
        // the cofactor matrix's columns c1 x c2, c2 x c0, c0 x c1 (static
        // meshes only: `PcGpuReject::FlatSkinned`).
        let c0 = vec3<f32>(inst.m0.x, inst.m1.x, inst.m2.x);
        let c1 = vec3<f32>(inst.m0.y, inst.m1.y, inst.m2.y);
        let c2 = vec3<f32>(inst.m0.z, inst.m1.z, inst.m2.z);
        n = cross(c1, c2) * v.face.x + cross(c2, c0) * v.face.y + cross(c0, c1) * v.face.z;
        if (inst.misc.w & FLAG_REWOUND) != 0u {
            n = -n; // wound the other way
        }
    }

    // Light factors (`Setup::shade_with`).
    var k = vec3<f32>(1.0);
    if shading != SHADING_UNLIT {
        let diffuse = -dot(normalize(n), ctx.sun.xyz);
        // A metal keeps less of the diffuse (`surface::diffuse`; a factor of
        // exactly 1 without metal).
        let d = (1.0 - ctx.sun.w) * select(0.0, diffuse, diffuse > 0.0)
            * (1.0 - f32(inst.palette.x >> 24u) / 255.0);
        if ctx.ground.w > 0.5 {
            // The two-color ambient and the rim (`Terms::light` in
            // render3d/lit.rs): the ambient from the ground to the sky by
            // the normal's height, plus (1 - n.v)^2 of the rim.
            let nn = normalize(n);
            let t = clamp(nn.y * 0.5 + 0.5, 0.0, 1.0);
            let amb = ctx.ground.rgb + (ctx.ambient.rgb - ctx.ground.rgb) * t;
            k = ctx.sun.w * amb + d * ctx.sun_color.rgb;
            if ctx.rim.w > 0.5 {
                let to_eye = ctx.eye.xyz - world;
                let len2 = dot(to_eye, to_eye);
                if len2 > 0.0 {
                    let e = 1.0 - clamp(dot(nn, to_eye) * inverseSqrt(len2), 0.0, 1.0);
                    k += ctx.rim.rgb * (e * e);
                }
            }
        } else if ctx.sun_color.w > 0.5 {
            k = vec3<f32>(ctx.sun.w + d);
        } else {
            k = ctx.sun.w * ctx.ambient.rgb + d * ctx.sun_color.rgb;
        }
    }

    // The baked color times its palette entry (`palette_mul`: rounded,
    // slot 0 kept), then tint x light, then emissive (`finish_unfogged`).
    var c = v.color;
    let slot = min(v.skin.z, 4u);
    if slot > 0u {
        var entry = inst.palette.x;
        if slot == 2u {
            entry = inst.palette.y;
        } else if slot == 3u {
            entry = inst.palette.z;
        } else if slot == 4u {
            entry = inst.palette.w;
        }
        let e = unpack(entry);
        c = vec4<u32>((c.rgb * e.rgb + vec3<u32>(127u)) / 255u, c.a);
    }
    var weights = vec3<f32>(1.0);
    if (flags & FLAG_PAINTED) != 0u {
        weights = vec3<f32>(v.color.rgb) / 255.0;
        // (A painted liquid's alpha is its border, no opacity.)
        c = vec4<u32>(255u, 255u, 255u, select(v.color.a, 255u, (flags & FLAG_WHOLE) != 0u));
    }
    let tint = vec4<f32>(unpack(inst.misc.x)) / 255.0;
    let lit = min(floor(vec3<f32>(c.rgb) * tint.rgb * k), vec3<f32>(255.0));
    let glow = glow_of(inst);
    var rgb = min(lit + vec3<f32>(glow.rgb), vec3<f32>(255.0));
    if glow.a != STRENGTH_ONE {
        // `surface::glow`: past white, for the texture and then the target
        // to cut.
        rgb = lit + vec3<f32>(glow.rgb) * (f32(glow.a) / f32(STRENGTH_ONE));
    }
    var alpha = floor(f32(c.a) * tint.a);
    // Fog per vertex by view depth (`Setup::fog`, truncated like
    // `lerp_color`), interpolated like the CPU path's vertex colors: the
    // oracle. Per pixel looked better on big floors the CPU path doesn't
    // split, and missed the CPU frame by 2.7/255 on the showcase river.
    // A multiply draw (ADR 0085) fades to white, which multiplies by one:
    // the fog takes its alpha, so a dark texture fades too.
    var fogged = rgb;
    if ctx.fog_color.w > 0.5 {
        let f = clamp((p.z - ctx.fog_range.x) / (ctx.fog_range.y - ctx.fog_range.x), 0.0, 1.0);
        if (inst.misc.w & FLAG_MULTIPLY) != 0u {
            alpha = alpha * (1.0 - f);
        } else {
            fogged = floor(rgb + (ctx.fog_color.rgb - rgb) * f);
        }
    }
    let color = vec4<f32>(fogged, alpha) / 255.0;

    var out: MeshOut;
    out.clip = vec4<f32>(p.x * ctx.proj.x, p.y * ctx.proj.y, p.z - ctx.proj.z, p.z);
    if (flags & FLAG_DECAL) != 0u && out.clip.z > 0.0 {
        // Four steps, and what the depth changes over the rasterizer's
        // rounding of the two surfaces' corners (`surface::snap_depth`: 2 x
        // 1/128 of a pixel, 64 steps at most): for the plane n.p = c the
        // depth 1 - near / z has the screen gradient near n.xy / (focal c).
        // A skeleton's face is in its joint's space: the steps alone.
        var slope = 0.0;
        if (flags & FLAG_SKINNED) == 0u {
            let c0 = vec3<f32>(inst.mv0.x, inst.mv1.x, inst.mv2.x);
            let c1 = vec3<f32>(inst.mv0.y, inst.mv1.y, inst.mv2.y);
            let c2 = vec3<f32>(inst.mv0.z, inst.mv1.z, inst.mv2.z);
            let f = cross(c1, c2) * v.face.x + cross(c2, c0) * v.face.y
                + cross(c0, c1) * v.face.z;
            let c = max(abs(dot(f, p)), 1e-20);
            slope = min(
                ctx.proj.z * (abs(f.x) + abs(f.y)) / (64.0 * ctx.proj.w * c),
                64.0 * DEPTH_STEP,
            );
        }
        out.clip.z = max(out.clip.z - (4.0 * DEPTH_STEP + slope) * p.z, 0.0);
    }
    if hidden {
        out.clip = vec4<f32>(0.0);
    }
    out.color = color;
    out.color_w = color * p.z;
    let scroll = vec2<u32>(
        inst.misc.w & 0xFFFFu,
        ((inst.palette.y >> 24u) << 8u) | (inst.palette.z >> 24u),
    );
    out.uv = v.uv + vec2<f32>(scroll) / 65536.0;
    out.view_z = p.z;
    out.params = vec3<f32>(
        select(0.0, 1.0, (flags & FLAG_AFFINE) != 0u),
        f32((1u << ((inst.misc.w >> DETAIL_SHIFT) & FOUR_BITS)) >> 1u),
        f32(mesh_cut(inst)),
    );
    out.weights = weights;
    var mv: MeshVert;
    mv.weights = vec4<f32>(weights, f32(v.color.a) / 255.0);
    mv.out = out;
    mv.view = p;
    mv.world = world;
    // An unlit draw's zero normal leaves it to the vertex color
    // (`shade_lit`), as the CPU path's surface does.
    mv.normal = select(normalize(n), vec3<f32>(0.0), shading == SHADING_UNLIT);
    mv.normal_len2 = dot(n, n);
    mv.raw = vec3<f32>(c.rgb) / 255.0;
    mv.base = vec4<f32>(vec3<f32>(c.rgb) * tint.rgb, f32(c.a) * tint.a) / 255.0;
    return mv;
}

// The detail layer's factor (white without one): `detail_texel` in
// shaders.wgsl.
fn detail_factor(uv: vec2<f32>, scale: f32) -> vec4<f32> {
    let d = textureSample(t_detail, s_detail, uv * max(scale, 1.0));
    if scale > 0.0 {
        return vec4<f32>(d.rgb, 1.0);
    }
    return vec4<f32>(1.0);
}

// `Blend::Multiply` (ADR 0085): what the frame is multiplied by, white where
// the draw's alpha is 0, and never past white (a float target would take it).
// `blend::twin` mixes in linear light instead.
fn mul_mix(c: vec4<f32>) -> vec4<f32> {
    let by = min(c.rgb, vec3<f32>(1.0));
    return vec4<f32>(mix(vec3<f32>(1.0), by, c.a), 1.0);
}

@fragment
fn fs_mesh(in: MeshOut) -> @location(0) vec4<f32> {
    return mesh_color(in);
}

@fragment
fn fs_mesh_mul(in: MeshOut) -> @location(0) vec4<f32> {
    return mul_mix(mesh_color(in));
}

fn mesh_color(in: MeshOut) -> vec4<f32> {
    // Sampled unconditionally: textureSample requires uniform control flow.
    let detail = detail_factor(in.uv, in.params.y);
    // The draw's surface layers over its texture (layers.wgsl).
    let base = textureSample(t_sprite, s_sprite, in.uv);
    let texel = vec4<f32>(layered(in.uv, base, vec4<f32>(in.weights, 1.0), vec3<f32>(0.0)).rgb, base.a);
    var c = in.color;
    if in.params.x > 0.5 {
        c = in.color_w / in.view_z;
    }
    return texel * c * detail;
}

// A texture whose alpha is a mask (`SpriteAlpha::Cutout`: a fence, leaves;
// or any one under `Renderer::set_alpha_cutoff`): cut and opaque, so it
// writes depth like any opaque draw instead of blending back to front on the
// CPU path. Its own pipelines: a `discard` in `fs_mesh` would cost every
// draw its early depth test.
@fragment
fn fs_mesh_cut(in: MeshOut) -> @location(0) vec4<f32> {
    let c = mesh_color(in);
    if cut_out(c.a, u32(in.params.z + 0.5), in.clip.xy) {
        discard;
    }
    return vec4<f32>(c.rgb, 1.0);
}

// Blinn-Phong lobe for gloss 0..1 (`specular` in shaders.wgsl).
fn specular(n: vec3<f32>, l: vec3<f32>, v: vec3<f32>, gloss: f32) -> f32 {
    let h = normalize(l + v);
    let e = mix(8.0, 256.0, gloss * gloss);
    return pow(max(dot(n, h), 0.0), e) * gloss * (e + 8.0) / 64.0;
}
