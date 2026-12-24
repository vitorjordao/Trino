
// ---------------------------------------------------------------------------
// Surface layers (Bongo-Kart #82, ADR 0047): up to three textures over a
// draw's texture, weighed by a control texture's R, G and B and blended by
// height; the base drawn a second time (turned and scaled) where the
// control's alpha says, which hides its repetition; and, on the per-pixel
// tier, the blended height tilting the normal (relief).
// `trino_core::layers::shade` is the CPU reference (the renderer's tests).
//
// Appended to the scene module (shaders.wgsl, the CPU T&L's triangles) and
// to the GPU T&L's modules (shaders_tnl.wgsl): group 1, after the texture
// and the detail layer. A draw without layers binds `head.x = 0` and
// samples nothing here; the branch reads a uniform, so it is uniform
// control flow and the samples inside are allowed.

struct LayerParams {
    // x: 0 = none, 1 = weighed by the control, 2 = by the control times the
    // vertex colors (`SurfaceLayers::vertex_weights`), y: the control's UV scale,
    // z: relief (the height's span in world units), w: 1 = untile the base.
    head: vec4<f32>,
    // Per slot: x: UV scale, y: cos, z: sin of its turn, w: the blend
    // (0 empty, 1 height, 2 overlay, 3 multiply).
    a: array<vec4<f32>, 3>,
    // Per slot: x: the height blend's sharpness 0..1, yz: what a scrolling
    // draw adds to the slot's UV for the whole repeats its own UV dropped
    // (`LayerUniform::scrolled`; 0 without scroll).
    b: array<vec4<f32>, 3>,
    // The same: xy: the control's, zw: the untiled base sample's.
    shift: vec4<f32>,
};

@group(1) @binding(4) var t_layer0: texture_2d<f32>;
@group(1) @binding(5) var t_layer1: texture_2d<f32>;
@group(1) @binding(6) var t_layer2: texture_2d<f32>;
@group(1) @binding(7) var t_layer_mask: texture_2d<f32>;
@group(1) @binding(8) var s_layer: sampler;
@group(1) @binding(9) var<uniform> layer_params: LayerParams;

// `trino_core::layers::UNTILE_*` (turn 0.37 → 95/256 of a turn).
const UNTILE_SCALE: f32 = 0.618;

fn layer_luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

// A slot's UV: scaled, then turned (`SurfaceLayer::uv`).
fn layer_uv(uv: vec2<f32>, a: vec4<f32>) -> vec2<f32> {
    let s = uv * a.x;
    return vec2<f32>(a.y * s.x - a.z * s.y, a.z * s.x + a.y * s.y);
}

// One slot over the surface (rgb, height in w) with weight `w`
// (`trino_core::layers::layer_over`).
fn layer_over(under: vec4<f32>, t: vec4<f32>, w0: f32, a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    let w = clamp(w0, 0.0, 1.0);
    let mode = u32(a.w + 0.5);
    if mode == 1u {
        let s = 2.0 * w - 1.0;
        let e = t.a - under.w;
        let k = max(1.0 - b.x, 0.02);
        let f = smoothstep(-k, k, s + e * (1.0 - abs(s)));
        return vec4<f32>(mix(under.rgb, t.rgb, f), mix(under.w, t.a, f));
    }
    if mode == 2u {
        return vec4<f32>(under.rgb * (vec3<f32>(1.0) + (2.0 * t.rgb - vec3<f32>(1.0)) * w), under.w + (t.a - 0.5) * w);
    }
    if mode == 3u {
        return vec4<f32>(under.rgb * (vec3<f32>(1.0) + (t.rgb - vec3<f32>(1.0)) * w), under.w);
    }
    return under;
}

// The base texel `base` at `uv` through the draw's layers: rgb, and the
// blended height in w (the base's luma without layers). `vertex`: the
// interpolated vertex color of a draw whose vertices weigh its layers. Call it where
// control flow is uniform (top of a fragment), as `textureSample` asks.
fn layered(uv: vec2<f32>, base: vec4<f32>, vertex: vec3<f32>) -> vec4<f32> {
    if layer_params.head.x < 0.5 {
        return vec4<f32>(base.rgb, layer_luma(base.rgb));
    }
    let m = textureSample(t_layer_mask, s_layer, uv * layer_params.head.y + layer_params.shift.xy);
    // The untiled second sample: turned 95/256 of a turn, scaled, shifted
    // (`SurfaceLayers::untile_uv`).
    let su = uv * UNTILE_SCALE;
    let cu = -0.6895405;
    let sn = 0.7242471;
    let uv2 = vec2<f32>(cu * su.x - sn * su.y + 0.5, sn * su.x + cu * su.y + 0.25);
    let b2 = textureSample(t_sprite, s_sprite, uv2 + layer_params.shift.zw);
    let t0 = textureSample(t_layer0, s_layer, layer_uv(uv, layer_params.a[0]) + layer_params.b[0].yz);
    let t1 = textureSample(t_layer1, s_layer, layer_uv(uv, layer_params.a[1]) + layer_params.b[1].yz);
    let t2 = textureSample(t_layer2, s_layer, layer_uv(uv, layer_params.a[2]) + layer_params.b[2].yz);
    var rgb = base.rgb;
    if layer_params.head.w > 0.5 {
        rgb = mix(rgb, b2.rgb, smoothstep(0.35, 0.65, m.a));
    }
    var w = m.rgb;
    if layer_params.head.x > 1.5 {
        w = w * vertex;
    }
    var s = vec4<f32>(rgb, layer_luma(rgb));
    s = layer_over(s, t0, w.r, layer_params.a[0], layer_params.b[0]);
    s = layer_over(s, t1, w.g, layer_params.a[1], layer_params.b[1]);
    s = layer_over(s, t2, w.b, layer_params.a[2], layer_params.b[2]);
    return s;
}

// The relief's tilted normal (per-pixel tier): Mikkelsen's surface
// gradient ("Bump Mapping Unparametrized Surfaces on the GPU", 2010) from
// the screen derivatives of the world position and of the blended height
// `h` (spanning `head.z` world units). `n` is the interpolated normal,
// unnormalized (zero for unlit draws, returned as is). Derivatives need
// uniform control flow: call it at the top of the fragment.
fn layer_relief(n: vec3<f32>, world: vec3<f32>, h: f32) -> vec3<f32> {
    let dpx = dpdx(world);
    let dpy = dpdy(world);
    let span = layer_params.head.z;
    let dhx = dpdx(h) * span;
    let dhy = dpdy(h) * span;
    if span <= 0.0 || dot(n, n) < 1e-8 {
        return n;
    }
    let nn = normalize(n);
    let r1 = cross(dpy, nn);
    let r2 = cross(nn, dpx);
    let det = dot(dpx, r1);
    let grad = sign(det) * (dhx * r1 + dhy * r2);
    let t = abs(det) * nn - grad;
    if dot(t, t) < 1e-20 {
        return nn;
    }
    return normalize(t);
}

// The ambient that keeps `amb` in proportion to the diffuse a metal has left:
// what `layer_relief_gain` takes for a metal's light (`amb` without metal).
fn metal_ambient(amb: f32, metal: f32) -> f32 {
    if metal <= 0.0 {
        return amb;
    }
    return amb / max(amb + (1.0 - amb) * (1.0 - metal), 1e-3);
}

// How much brighter the sun leaves the tilted normal `nr` than the flat
// one `n` (the vertex color carries the flat one's diffuse): ambient `amb`
// plus the diffuse share, as a ratio, kept within 0..2.
fn layer_relief_gain(n: vec3<f32>, nr: vec3<f32>, to_sun: vec3<f32>, amb: f32) -> f32 {
    if layer_params.head.z <= 0.0 || dot(n, n) < 1e-8 {
        return 1.0;
    }
    let d0 = max(dot(normalize(n), to_sun), 0.0);
    let d1 = max(dot(nr, to_sun), 0.0);
    return clamp((amb + (1.0 - amb) * d1) / max(amb + (1.0 - amb) * d0, 0.05), 0.0, 2.0);
}
