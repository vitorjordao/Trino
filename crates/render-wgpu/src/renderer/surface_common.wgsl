
// ---------------------------------------------------------------------------
// What the surfaces with maps (`surface.wgsl`) and the palettes
// (`palette.wgsl`) share: the pixel they give the patched modules, the
// directions of a texture on it and the base tier's light.

// What a pixel is made of, before any light.
struct SurfPixel {
    // The draw's texture as it is (its alpha counts).
    base: vec4<f32>,
    // rgb: the color under the layers; w: the blended height.
    surf: vec4<f32>,
    // The direction under every slope on it. Any length; zero for a draw
    // without normals.
    normal: vec3<f32>,
    // Below 0: the draw's own.
    gloss: f32,
    metal: f32,
    // What is left of the ambient light, and of the sun in the shadow the
    // height throws on itself.
    occlusion: f32,
    self_shadow: f32,
    // Where the texture is read, and the point it stands for: the pixel's
    // own, unless a parallax moves them.
    uv: vec2<f32>,
    world: vec3<f32>,
};

// The gloss and the metalness of this pixel, for code that only has the
// draw's (`shade_lit`).
var<private> surf_shine: vec2<f32> = vec2<f32>(-1.0, -1.0);

fn surf_or(map: f32, draw: f32) -> f32 {
    return select(draw, map, map >= 0.0);
}

// How far this pixel is under the frame's waterline
// (`trino_core::layers::wetness`).
var<private> surf_wet: f32 = 0.0;

// The gloss of this pixel (`wet_gloss` of the map's, else the draw's).
fn surf_gloss(map: f32, draw: f32) -> f32 {
    let g = surf_or(map, draw);
    return g + (max(g, 0.8) - g) * surf_wet;
}

// The directions of a texture on a surface (`trino_core::surface_set::Frame`).
struct SurfFrame {
    // Where u grows, and up the picture.
    t: vec3<f32>,
    b: vec3<f32>,
    n: vec3<f32>,
    // u and v per world unit along t and b.
    per_m: vec2<f32>,
    ok: bool,
};

// `frame_from`: from how the place and the texture coordinate change from
// pixel to pixel. Each direction is solved apart: mirrored and turned
// coordinates need nothing more, and a mesh needs no tangents.
fn surf_frame(dpx: vec3<f32>, dpy: vec3<f32>, dx: vec2<f32>, dy: vec2<f32>, n: vec3<f32>) -> SurfFrame {
    var f: SurfFrame;
    let det = dx.x * dy.y - dx.y * dy.x;
    let n2 = dot(n, n);
    if !(abs(det) > 1e-5 * length(dx) * length(dy) && n2 > 1e-8) {
        return f;
    }
    f.n = n * inverseSqrt(n2);
    var pu = (dpx * dy.y - dpy * dx.y) / det;
    var pv = (dpy * dx.x - dpx * dy.x) / det;
    pu -= f.n * dot(f.n, pu);
    pv -= f.n * dot(f.n, pv);
    let long = vec2<f32>(length(pu), length(pv));
    if !(min(long.x, long.y) > 1e-12) {
        return f;
    }
    f.t = pu / long.x;
    f.b = -pv / long.y;
    f.per_m = 1.0 / long;
    f.ok = true;
    return f;
}

// The slope in a normal map's texel, as a gradient (`normal_gradient`). 128
// is a byte's middle: a flat texel is flat to the bit. Blue isn't read: two
// channels are all BC5 keeps.
fn surf_map_gradient(rg: vec2<f32>, f: SurfFrame, strength: f32) -> vec3<f32> {
    let m = (rg * 255.0 - 128.0) / 127.0 * strength;
    let z = sqrt(max(1.0 - dot(m, m), 1.0 / 16384.0));
    return (f.t * m.x + f.b * m.y) * (-1.0 / z);
}

// The slope of a height in world units from its change from pixel to pixel
// (`height_gradient`; `layer_relief`'s).
fn surf_height_gradient(dpx: vec3<f32>, dpy: vec3<f32>, dh: vec2<f32>, n: vec3<f32>) -> vec3<f32> {
    let r1 = cross(dpy, n);
    let r2 = cross(n, dpx);
    let det = dot(dpx, r1);
    if abs(det) < 1e-20 {
        return vec3<f32>(0.0);
    }
    return (r1 * dh.x + r2 * dh.y) / det;
}

// The draw's detail layer at the pixel (white without one): `at` is where the
// texture is read, `uv` the coordinate as it comes.
fn surf_detail(at: vec2<f32>, uv: vec2<f32>, scale: f32) -> vec4<f32> {
    let dx = dpdx(uv) * scale;
    let dy = dpdy(uv) * scale;
    if scale <= 0.0 {
        return vec4<f32>(1.0);
    }
    return vec4<f32>(textureSampleGrad(t_detail, s_detail, at * scale, dx, dy).rgb, 1.0);
}

// The base tier's light on this pixel over what its vertices were lit by
// (`base_gain`): they hold the ambient `amb` and the sun on `n`; the pixel
// wants the sun on its own normal, less what a metal gives up, and the
// ambient its occlusion leaves.
fn surf_gain(p: SurfPixel, n: vec3<f32>, to_sun: vec3<f32>, amb: f32) -> f32 {
    if dot(n, n) < 1e-8 {
        return 1.0;
    }
    let d0 = max(dot(normalize(n), to_sun), 0.0);
    let d1 = max(dot(normalize(p.normal), to_sun), 0.0) * p.self_shadow * (1.0 - max(p.metal, 0.0));
    return clamp((amb * p.occlusion + (1.0 - amb) * d1) / max(amb + (1.0 - amb) * d0, 0.05), 0.0, 2.0);
}
