// Inverted-hull outline along smooth normals (issue #400, ADR 0115).
// Draws back faces only (front faces culled), pushed in clip space along the
// skinned smooth normal (from TMDL `TOON`, or the mesh normal when absent) by
// `px` pixels at 1080p, modulated by per-vertex `_LINE`, clamped between
// `min_px` and `max_px`, unlit with fog.
//
// Matches `trino_core::HullOutline::offset` and `cpu_tnl::tessellate_hull`.
// `OUTLINE_LINEAR` is switched to `true` by `toon::outline_wgsl` for the
// linear-light tier (fog mixes in linear light, then sRGB-encodes).

const OUTLINE_LINEAR: bool = false;

struct Globals {
    screen: vec2<f32>,
    look: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct LayerParams {
    head: vec4<f32>,
    a: array<vec4<f32>, 3>,
    b: array<vec4<f32>, 3>,
    shift: vec4<f32>,
    liquid: array<vec4<f32>, 27>,
};

@group(1) @binding(9) var<uniform> layer_params: LayerParams;

struct MeshCtx {
    proj: vec4<f32>,
    sun: vec4<f32>,
    sun_color: vec4<f32>,
    ambient: vec4<f32>,
    fog_color: vec4<f32>,
    fog_range: vec4<f32>,
    view_up: vec4<f32>,
    ground: vec4<f32>,
    rim: vec4<f32>,
    eye: vec4<f32>,
};

@group(2) @binding(0) var<uniform> ctx: MeshCtx;

struct Joints {
    rows: array<vec4<f32>, 384>,
};

@group(2) @binding(1) var<uniform> joints: Joints;

const FLAG_SKINNED: u32 = 8u;
const FLAG_WEIGHTS4: u32 = 32u;
const FLAG_SKEWED: u32 = 65536u;
const WEIGHT_STEP: f32 = 1.0 / 255.0;

struct OutlineIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) skin: vec4<u32>,
    @location(3) skin2: vec4<u32>,
};

struct OutlineInst {
    @location(4) mv0: vec4<f32>,
    @location(5) mv1: vec4<f32>,
    @location(6) mv2: vec4<f32>,
    @location(7) misc: vec4<u32>,
};

struct OutlineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec3<f32>,
};

fn xform_point(r0: vec4<f32>, r1: vec4<f32>, r2: vec4<f32>, p: vec3<f32>) -> vec3<f32> {
    let q = vec4<f32>(p, 1.0);
    return vec3<f32>(dot(r0, q), dot(r1, q), dot(r2, q));
}

fn xform_dir(r0: vec4<f32>, r1: vec4<f32>, r2: vec4<f32>, d: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(r0.xyz, d), dot(r1.xyz, d), dot(r2.xyz, d));
}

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

fn mul_row(a: vec4<f32>, b0: vec4<f32>, b1: vec4<f32>, b2: vec4<f32>) -> vec4<f32> {
    return a.x * b0 + a.y * b1 + a.z * b2 + vec4<f32>(0.0, 0.0, 0.0, a.w);
}

struct PosedView {
    view: vec3<f32>,
    normal: vec3<f32>,
};

fn posed_view(j: u32, inst: OutlineInst, pos: vec3<f32>, n: vec3<f32>) -> PosedView {
    let s0 = joints.rows[j * 3u];
    let s1 = joints.rows[j * 3u + 1u];
    let s2 = joints.rows[j * 3u + 2u];
    let r0 = mul_row(inst.mv0, s0, s1, s2);
    let r1 = mul_row(inst.mv1, s0, s1, s2);
    let r2 = mul_row(inst.mv2, s0, s1, s2);
    var out: PosedView;
    out.view = xform_point(r0, r1, r2, pos);
    if (inst.misc.w & FLAG_SKEWED) != 0u {
        out.normal = xform_normal(r0, r1, r2, n);
    } else {
        out.normal = xform_dir(r0, r1, r2, n);
    }
    return out;
}

fn outline_encode(l: vec3<f32>) -> vec3<f32> {
    let c = max(l, vec3<f32>(0.0));
    return select(
        1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055,
        c * 12.92,
        c <= vec3<f32>(0.0031308),
    );
}

@vertex
fn vs_outline(
    v: OutlineIn,
    inst: OutlineInst,
    @location(8) smooth_n: vec4<f32>,
    @location(9) toon_attr: vec4<u32>,
) -> OutlineOut {
    let has_smooth = smooth_n.w > 0.5 && dot(smooth_n.xyz, smooth_n.xyz) > 1e-6;
    let n_model = select(v.normal, normalize(smooth_n.xyz), has_smooth);
    let flags = inst.misc.z;
    var p: vec3<f32>;
    var nv: vec3<f32>;
    if (flags & FLAG_SKINNED) != 0u {
        let a = posed_view(v.skin.x, inst, v.pos, n_model);
        let b = posed_view(v.skin.y, inst, v.pos, n_model);
        if (flags & FLAG_WEIGHTS4) != 0u {
            let c = posed_view(v.skin.w, inst, v.pos, n_model);
            let d = posed_view(v.skin2.x, inst, v.pos, n_model);
            let w0 = f32(255u - v.skin2.y - v.skin2.z - v.skin2.w) * WEIGHT_STEP;
            let w1 = f32(v.skin2.y) * WEIGHT_STEP;
            let w2 = f32(v.skin2.z) * WEIGHT_STEP;
            let w3 = f32(v.skin2.w) * WEIGHT_STEP;
            p = a.view * w0 + b.view * w1 + c.view * w2 + d.view * w3;
            nv = a.normal * w0 + b.normal * w1 + c.normal * w2 + d.normal * w3;
        } else {
            let w = f32(v.skin2.y) * WEIGHT_STEP;
            p = a.view + (b.view - a.view) * w;
            nv = a.normal + (b.normal - a.normal) * w;
        }
    } else {
        p = xform_point(inst.mv0, inst.mv1, inst.mv2, v.pos);
        if (inst.misc.w & FLAG_SKEWED) != 0u {
            nv = xform_normal(inst.mv0, inst.mv1, inst.mv2, n_model);
        } else {
            nv = xform_dir(inst.mv0, inst.mv1, inst.mv2, n_model);
        }
    }

    var clip = vec4<f32>(p.x * ctx.proj.x, p.y * ctx.proj.y, p.z - ctx.proj.z, p.z);
    let px = layer_params.b[1].x;
    let min_px = layer_params.b[1].y;
    let max_px = layer_params.b[1].z;
    let per_vert = layer_params.b[1].w > 0.5;
    let vw = select(1.0, f32(toon_attr.y) / 255.0, per_vert);
    let len2 = dot(nv, nv);
    if px > 0.0 && vw > 0.0 && p.z > 0.0 && len2 > 1e-12 && globals.screen.x > 0.0 && globals.screen.y > 0.0 {
        let scale = globals.screen.y / 1080.0;
        let z = max(p.z, 0.05);
        let dist = 1.0 + 0.12 * (2.0 / z - 0.5);
        let lo = max(min_px, 0.0);
        let hi = max(max_px, lo) * max(scale, 1.0);
        let w = clamp(px * scale * dist, lo, hi) * vw;
        let inv = inverseSqrt(len2);
        clip.x += nv.x * inv * w * (2.0 / globals.screen.x) * p.z;
        clip.y += nv.y * inv * w * (2.0 / globals.screen.y) * p.z;
    }

    var rgb: vec3<f32>;
    if OUTLINE_LINEAR {
        rgb = layer_params.liquid[0].rgb;
        if layer_params.liquid[1].w > 0.5 {
            let f = clamp((p.z - ctx.fog_range.x) / (ctx.fog_range.y - ctx.fog_range.x), 0.0, 1.0);
            rgb = mix(rgb, layer_params.liquid[1].rgb, f);
        }
        rgb = outline_encode(rgb);
    } else {
        rgb = layer_params.b[2].rgb;
        if ctx.fog_color.w > 0.5 {
            let f = clamp((p.z - ctx.fog_range.x) / (ctx.fog_range.y - ctx.fog_range.x), 0.0, 1.0);
            rgb = mix(rgb, ctx.fog_color.rgb / 255.0, f);
        }
    }

    var out: OutlineOut;
    out.clip = clip;
    out.color = rgb;
    return out;
}

@fragment
fn fs_outline(in: OutlineOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
}
