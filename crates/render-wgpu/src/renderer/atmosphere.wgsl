// The atmosphere (ADR 0048): exponential height fog lit by the sun over the
// finished 3D, and sun shafts. `trino_core::atmosphere` is the reference.
//
// Full-screen passes, after the frame's last 3D draw (and the AO and the
// shadow map's composite), before the post stack and the 2D on top:
//   fs_mask       half resolution (a quarter above 540 lines): how much of
//                 each block is sky (2x2 samples), times the sun's lobe at
//                 its center (the shafts' light source);
//   fs_coarse,    a radial blur of that toward the sun's place on the screen:
//   fs_fine       16 taps over the whole way to the sun, then 8 taps over one
//                 coarse step (128 taps in effect, no banding);
//   fs_composite  full resolution, blended over the scene (premultiplied:
//                 One, OneMinusSrcAlpha; the frame's alpha stays): the fog's
//                 color times its opacity, plus the shafts.
// A pixel's ray comes from the depth `1 - NEAR/z` and the T&L's projection
// run backwards (as the AO's): exact per pixel, the same on both T&L paths.
// Every input is fixed per pixel (no per-frame noise).

struct AtmosParams {
    // The picture's size in use, pixels, and the projection's center.
    size: vec2<f32>,
    center: vec2<f32>,
    focal: f32,
    near: f32,
    start: f32,
    sky_distance: f32,
    density: f32,
    falloff: f32,
    // The eye's height above `base_height`.
    eye_height: f32,
    max_opacity: f32,
    // xyz: the world's up in view space; w: the sun's lobe exponent.
    up: vec4<f32>,
    // xyz: toward the sun in view space; w: the shafts' strength this
    // frame (their setting times the sun's fade on the screen; 0: none).
    sun: vec4<f32>,
    // rgb; w: the sky's most opacity (`sky_opacity`).
    color: vec4<f32>,
    sun_color: vec4<f32>,
    // xy: the sun on the picture, pixels; zw: the shaft targets' allocated
    // size, texels.
    sun_px: vec4<f32>,
    // xy: the shaft targets' size in use; z: picture pixels per shaft texel.
    shaft: vec4<f32>,
};

@group(0) @binding(0) var<uniform> P: AtmosParams;
@group(0) @binding(1) var t_depth: texture_depth_2d;
@group(0) @binding(2) var t_shaft: texture_2d<f32>;
// Binding 3: WebGL2's nearest sampler for the depth (`depth_as_float`).
@group(0) @binding(4) var s_linear: sampler;

struct FullOut {
    @builtin(position) clip: vec4<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> FullOut {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    var out: FullOut;
    out.clip = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    return out;
}

// The depth at pixel `p` (the one read of it: WebGL2 reads it as a float
// texture, `depth_as_float` in mod.rs).
fn load_depth(p: vec2<i32>) -> f32 {
    return textureLoad(t_depth, p, 0);
}

struct Ray {
    // Unit direction in view space.
    dir: vec3<f32>,
    // Distance from the eye, at most `sky_distance`.
    dist: f32,
    // 1: sky (nothing drawn, or drawn past `sky_distance`).
    sky: f32,
};

// The view-space ray through a point of the picture (pixels), z = 1.
fn view_ray(s: vec2<f32>) -> vec3<f32> {
    return vec3<f32>((s.x - P.center.x) / P.focal, -(s.y - P.center.y) / P.focal, 1.0);
}

fn ray_at(p: vec2<i32>) -> Ray {
    let q = clamp(p, vec2<i32>(0, 0), vec2<i32>(P.size) - vec2<i32>(1, 1));
    let d = load_depth(q);
    let v = view_ray(vec2<f32>(q) + vec2<f32>(0.5, 0.5));
    let len = length(v);
    var r: Ray;
    r.dir = v / len;
    r.dist = P.sky_distance;
    r.sky = 1.0;
    if d < 1.0 {
        // View depth z, and the point at v * z.
        let dist = P.near / max(1.0 - d, 1e-7) * len;
        if dist < P.sky_distance {
            r.dist = dist;
            r.sky = 0.0;
        }
    }
    return r;
}

// `(1 - e^-x) / x`: its series where `x` is small (no division by a level
// ray's zero, no cancellation), as `trino_core::atmosphere` does.
fn spread(x: f32) -> f32 {
    if abs(x) < 0.05 {
        return 1.0 - x * (0.5 - x * (1.0 / 6.0 - x * (1.0 / 24.0 - x * (1.0 / 120.0 - x / 720.0))));
    }
    return (1.0 - exp(min(-x, 80.0))) / x;
}

// The fog's extinction integrated from `start` to `dist` along a ray that
// rises `rise` per meter (`Atmosphere::optical_depth`).
fn optical_depth(rise: f32, dist: f32) -> f32 {
    let len = min(dist, P.sky_distance) - P.start;
    if len <= 0.0 {
        return 0.0;
    }
    let h = P.eye_height + rise * P.start;
    let k = clamp(-P.falloff * h, -80.0, 40.0);
    let x = P.falloff * rise * len;
    return min(P.density * exp(k) * len * min(spread(x), 1e6), 64.0);
}

fn sun_amount(dir: vec3<f32>) -> f32 {
    return min(pow(max(dot(dir, P.sun.xyz), 1e-6), P.up.w), 1.0);
}

// The shafts' source: the core of the sun's glow (its lobe squared: twice
// `sun_power`), not the whole halo. The fog already draws the halo; a
// source as wide as it added it a second time, and a wide lobe (a hazy
// warm side, power 8-12) turned the open sky around the sun white. The
// radial blur still stretches the core across what stands in front of it:
// the rays. (To the fourth power the core crossing the picture's edge
// between posts made the light jump: 13% of the peak in a degree.)
fn shaft_source(dir: vec3<f32>) -> f32 {
    let s = sun_amount(dir);
    return s * s;
}

// A point in shaft texels to the targets' coordinates, kept inside the
// part in use (the targets can be larger: dynamic resolution).
fn shaft_uv(q: vec2<f32>) -> vec2<f32> {
    let hi = max(P.shaft.xy - vec2<f32>(0.5, 0.5), vec2<f32>(0.5, 0.5));
    return clamp(q, vec2<f32>(0.5, 0.5), hi) / P.sun_px.zw;
}

fn shaft_at(q: vec2<f32>) -> f32 {
    return textureSampleLevel(t_shaft, s_linear, shaft_uv(q), 0.0).r;
}

@fragment
fn fs_composite(in: FullOut) -> @location(0) vec4<f32> {
    let r = ray_at(vec2<i32>(in.clip.xy));
    let od = optical_depth(dot(r.dir, P.up.xyz), r.dist);
    let a = clamp(1.0 - exp(-od), 0.0, select(P.max_opacity, P.color.w, r.sky > 0.5));
    let fog = mix(P.color.rgb, P.sun_color.rgb, sun_amount(r.dir));
    var add = vec3<f32>(0.0, 0.0, 0.0);
    if P.sun.w > 0.0 {
        add = P.sun_color.rgb * (shaft_at(in.clip.xy / P.shaft.z) * P.sun.w);
    }
    // Nothing to add (the ground nearer than `start`, no shaft there):
    // the pixel is left alone, without the blend's read and write (the
    // pass is bound by them). Below 1/1024 the blend would round to the
    // same 8-bit value.
    if a < 1.0 / 1024.0 && max(add.r, max(add.g, add.b)) < 1.0 / 1024.0 {
        discard;
    }
    return vec4<f32>(fog * a + add, a);
}

@fragment
fn fs_mask(in: FullOut) -> @location(0) vec4<f32> {
    // Every pixel of a 2x2 block; one in each quadrant of a 4x4 one.
    let k = i32(P.shaft.z);
    let step = max(k / 2, 1);
    let t = vec2<i32>(in.clip.xy) * k + vec2<i32>(step / 2, step / 2);
    var sky = 0.0;
    for (var y = 0; y < 2; y++) {
        for (var x = 0; x < 2; x++) {
            sky += ray_at(t + vec2<i32>(x, y) * step).sky;
        }
    }
    let lobe = shaft_source(normalize(view_ray(in.clip.xy * P.shaft.z)));
    return vec4<f32>(sky * 0.25 * lobe, 0.0, 0.0, 1.0);
}

// The sun's lobe at a point off the picture (shaft texels): what is there
// is unknown, so open sky above the horizon and ground below it (a soft
// step). Without it the samples past an edge would all read the edge's
// texel, and a post crossing the edge would flicker every shaft.
fn glow_at(q: vec2<f32>) -> f32 {
    let v = normalize(view_ray(q * P.shaft.z));
    return shaft_source(v) * smoothstep(-0.01, 0.01, dot(v, P.up.xyz));
}

// The mean of the shaft texture along the way from `c` toward the sun:
// `taps` samples `frac` of the way apart, each `decay` times the last.
// `open`: a sample off the picture reads the open sky's lobe (the mask's
// pass), else the texture's edge (the fine pass: a short reach).
fn radial(c: vec2<f32>, taps: i32, frac: f32, decay: f32, open: bool) -> f32 {
    let sun = P.sun_px.xy / P.shaft.z;
    let delta = (sun - c) * frac;
    var sum = 0.0;
    var total = 0.0;
    var w = 1.0;
    for (var i = 0; i < taps; i++) {
        let q = c + delta * f32(i);
        let outside = q.x < 0.0 || q.y < 0.0 || q.x > P.shaft.x || q.y > P.shaft.y;
        var m = 0.0;
        if open && outside {
            m = glow_at(q);
        } else {
            m = shaft_at(q);
        }
        sum += m * w;
        total += w;
        w *= decay;
    }
    return sum / total;
}

const COARSE_TAPS: i32 = 16;
const FINE_TAPS: i32 = 8;

@fragment
fn fs_coarse(in: FullOut) -> @location(0) vec4<f32> {
    let v = radial(in.clip.xy, COARSE_TAPS, 1.0 / f32(COARSE_TAPS), 0.9, true);
    return vec4<f32>(v, 0.0, 0.0, 1.0);
}

@fragment
fn fs_fine(in: FullOut) -> @location(0) vec4<f32> {
    let v = radial(in.clip.xy, FINE_TAPS, 1.0 / f32(COARSE_TAPS * FINE_TAPS), 1.0, false);
    return vec4<f32>(v, 0.0, 0.0, 1.0);
}
