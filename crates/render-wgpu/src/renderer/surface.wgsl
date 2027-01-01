// ---------------------------------------------------------------------------
// Surfaces with maps (issue #365, ADR 0121): a normal map, a packed
// occlusion / roughness / metalness map and a height over a draw's texture
// and its layers. `trino_core::surface_set` is the CPU reference.
//
// Appended (surface.rs) to copies of the four modules that light per pixel:
// the CPU path's and the GPU T&L path's, each in the base and in the linear
// tier. Those copies read what `surf_pixel` gives in the place of the draw's
// own texel, normal, gloss and metal; the modules other draws use are not
// touched.

struct SurfParams {
    // x: the normal map's strength, yz: what the map's shine and metalness
    // are multiplied by, w: which maps there are (SURF_*).
    head: vec4<f32>,
    // x: the height's span in world units (the layers' relief, else the
    // map's), y: the parallax's depth, z: where it starts to fade, w: 1 / the
    // length of the fade.
    relief: vec4<f32>,
    // x: the parallax's steps, y: its shadow's, z: the quality level
    // (`SurfaceSetting`).
    march: vec4<f32>,
    // xy: the height map's size in texels.
    size: vec4<f32>,
    // A fourth layer (#188) and what comes after it.
    a3: vec4<f32>,
    b3: vec4<f32>,
    proj: vec4<f32>,
    water: vec4<f32>,
};

@group(1) @binding(10) var t_surf_normal: texture_2d<f32>;
@group(1) @binding(11) var t_surf_orm: texture_2d<f32>;
@group(1) @binding(12) var t_surf_height: texture_2d<f32>;
@group(1) @binding(13) var<uniform> surf_params: SurfParams;
// How the maps are read: filtered and from their chains whatever the base
// asks for (a normal map's nearest texel is a facet, far away a sparkle),
// repeating or clamped as the base is. Never the base's own sampler: a
// texture is read through one.
@group(1) @binding(15) var s_surf: sampler;

const SURF_NORMAL: u32 = 1u;
const SURF_ORM: u32 = 2u;
const SURF_HEIGHT: u32 = 4u;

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
fn surf_map_gradient(rg: vec2<f32>, f: SurfFrame) -> vec3<f32> {
    let m = (rg * 255.0 - 128.0) / 127.0 * surf_params.head.x;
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

// `layered` at a place whose rates of change are given: the color and the
// blended height.
fn surf_layered(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, base: vec4<f32>, weights: vec3<f32>) -> vec4<f32> {
    let head = layer_params.head;
    let m = textureSampleGrad(t_layer_mask, s_layer, uv * head.y + layer_params.shift.xy, dx * head.y, dy * head.y);
    var rgb = base.rgb;
    if head.w > 0.5 {
        // `SurfaceLayers::untile_uv`.
        let cu = -0.6895405;
        let sn = 0.7242471;
        let turn = mat2x2<f32>(cu, sn, -sn, cu) * UNTILE_SCALE;
        let at = turn * uv + vec2<f32>(0.5, 0.25) + layer_params.shift.zw;
        let b2 = textureSampleGrad(t_sprite, s_sprite, at, turn * dx, turn * dy);
        rgb = mix(rgb, b2.rgb, smoothstep(0.35, 0.65, m.a));
    }
    var w = m.rgb;
    if head.x > 1.5 {
        w = w * weights;
    }
    let a = layer_params.a;
    let b = layer_params.b;
    var s = vec4<f32>(rgb, layer_luma(rgb));
    if a[0].w > 0.5 {
        let t = textureSampleGrad(t_layer0, s_layer, layer_uv(uv, a[0]) + b[0].yz, layer_uv(dx, a[0]), layer_uv(dy, a[0]));
        s = layer_over(s, t, w.r, a[0], b[0]);
    }
    if a[1].w > 0.5 {
        let t = textureSampleGrad(t_layer1, s_layer, layer_uv(uv, a[1]) + b[1].yz, layer_uv(dx, a[1]), layer_uv(dy, a[1]));
        s = layer_over(s, t, w.g, a[1], b[1]);
    }
    if a[2].w > 0.5 {
        let t = textureSampleGrad(t_layer2, s_layer, layer_uv(uv, a[2]) + b[2].yz, layer_uv(dx, a[2]), layer_uv(dy, a[2]));
        s = layer_over(s, t, w.b, a[2], b[2]);
    }
    return s;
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

// Everything the maps say of a pixel. `n`: the interpolated normal, any
// length (zero for an unlit draw); `weights`: the vertex color that weighs
// the layers. `eye` and `to_sun` are for the parallax.
//
// Derivatives first, of the coordinates as they come: call it at the top of
// the fragment. Every texture is then read with them.
fn surf_pixel(uv: vec2<f32>, world: vec3<f32>, n: vec3<f32>, weights: vec3<f32>, eye: vec3<f32>, to_sun: vec3<f32>) -> SurfPixel {
    let dpx = dpdx(world);
    let dpy = dpdy(world);
    let dx = dpdx(uv);
    let dy = dpdy(uv);
    let maps = u32(surf_params.head.w + 0.5);
    let f = surf_frame(dpx, dpy, dx, dy, n);
    var p: SurfPixel;
    p.uv = uv;
    p.world = world;
    p.self_shadow = 1.0;

    p.base = textureSampleGrad(t_sprite, s_sprite, p.uv, dx, dy);
    p.surf = vec4<f32>(p.base.rgb, 0.0);
    if layer_params.head.x > 0.5 {
        p.surf = surf_layered(p.uv, dx, dy, p.base, weights);
    } else if (maps & SURF_HEIGHT) != 0u {
        p.surf.w = textureSampleGrad(t_surf_height, s_surf, p.uv, dx, dy).r;
    }
    let dh = vec2<f32>(dpdx(p.surf.w), dpdy(p.surf.w)) * surf_params.relief.x;

    // Slopes add up before the direction is unit again: a fine one rides a
    // coarse one. (A height needs no texture direction: layers weighed by the
    // vertices have relief where the coordinates are one point.)
    p.normal = n;
    let n2 = dot(n, n);
    if n2 > 1e-8 {
        let up = n * inverseSqrt(n2);
        var slope = vec3<f32>(0.0);
        if f.ok && (maps & SURF_NORMAL) != 0u {
            slope = surf_map_gradient(textureSampleGrad(t_surf_normal, s_surf, p.uv, dx, dy).rg, f);
        }
        slope += surf_height_gradient(dpx, dpy, dh, up);
        p.normal = up - slope;
    }

    p.occlusion = 1.0;
    p.gloss = -1.0;
    p.metal = -1.0;
    if (maps & SURF_ORM) != 0u {
        let orm = textureSampleGrad(t_surf_orm, s_surf, p.uv, dx, dy).rgb;
        p.occlusion = orm.r;
        p.gloss = (1.0 - orm.g) * surf_params.head.y;
        p.metal = orm.b * surf_params.head.z;
    }
    surf_shine = vec2<f32>(p.gloss, p.metal);
    return p;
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
