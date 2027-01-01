// ---------------------------------------------------------------------------
// Surfaces with maps (issue #365, ADR 0121): a normal map, a packed
// occlusion / roughness / metalness map and a height over a draw's texture
// and its layers. `trino_core::surface_set` is the CPU reference.
//
// A surface with a parallax (issue #366, ADR 0122) is read where the view
// ray meets the height (`surf_march`), not at the pixel.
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
    // (`SurfaceSetting`: 1 one shift, 2 a march, 3 with the relief's shadow).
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
const SURF_PARALLAX: u32 = 8u;
const SURF_SHADOW: u32 = 16u;
const SURF_STEPS_VIEW: u32 = 64u;

// `Parallax::MIN_VIEW_Z` and `SHADOW_SHARPNESS`.
const SURF_MIN_VIEW_Z: f32 = 0.1;
const SURF_SHADOW_SHARPNESS: f32 = 6.0;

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

// What a `*_depth` entry returns.
struct SurfOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

// The gloss and the metalness of this pixel, for code that only has the
// draw's (`shade_lit`).
var<private> surf_shine: vec2<f32> = vec2<f32>(-1.0, -1.0);
// How far past the flat face along the view ray the pixel's point is, and how
// far the eye is (the depth a `write_depth` surface writes).
var<private> surf_lift: vec2<f32> = vec2<f32>(0.0, 1.0);
// What of the sun the relief's shadow leaves.
var<private> surf_sun: f32 = 1.0;
// The samples the march took (the steps view).
var<private> surf_steps: u32 = 0u;
// The face the point shown lies under: its normal, and how far below it.
var<private> surf_under: vec4<f32>;

// Where the light's ray through the point shown crosses the face: what a
// shadow map is asked about. The face itself is in the map and the point shown
// lies behind it, so asked about where it is, a caster would shadow itself.
fn surf_lit_at(world: vec3<f32>, to_light: vec3<f32>) -> vec3<f32> {
    if !(surf_under.w > 0.0) {
        return world;
    }
    let l = normalize(to_light);
    return world + l * (surf_under.w / max(dot(surf_under.xyz, l), 0.1));
}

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

// --- parallax -----------------------------------------------------------
// `trino_core::surface_set` is the reference: `march`, `self_shadow`,
// `march_reads`, `march_height`, `steps_for`, `depth_after`.

// What the march reads a height from: the height map, or the layers'
// blended height, of which the two that weigh most here are read along the
// ray and the others keep what they have at the pixel.
struct SurfHeights {
    layered: bool,
    // Which of the base (1) and the slots (2, 4, 8) are read along the ray.
    reads: u32,
    // The base's and the slots' heights at the pixel.
    at: vec4<f32>,
    // The slots' weights.
    w: vec3<f32>,
};

fn surf_slot_uv(uv: vec2<f32>, i: u32) -> vec2<f32> {
    return layer_uv(uv, layer_params.a[i]) + layer_params.b[i].yz;
}

// The mip level of a height read, from the pixel's own derivatives: the
// march reads at a level (`textureSampleLevel`), which costs a fraction of a
// read with derivatives, and takes the longer axis.
fn surf_lod(dx: vec2<f32>, dy: vec2<f32>, size: vec2<u32>) -> f32 {
    let d = vec2<f32>(size);
    let x = dx * d;
    let y = dy * d;
    return 0.5 * log2(max(max(dot(x, x), dot(y, y)), 1.0));
}

// A slot's height (its alpha) at `uv`.
fn surf_slot_height(i: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> f32 {
    let a = layer_params.a[i];
    let at = surf_slot_uv(uv, i);
    let gx = layer_uv(dx, a);
    let gy = layer_uv(dy, a);
    if i == 0u {
        return textureSampleLevel(t_layer0, s_layer, at, surf_lod(gx, gy, textureDimensions(t_layer0))).a;
    }
    if i == 1u {
        return textureSampleLevel(t_layer1, s_layer, at, surf_lod(gx, gy, textureDimensions(t_layer1))).a;
    }
    return textureSampleLevel(t_layer2, s_layer, at, surf_lod(gx, gy, textureDimensions(t_layer2))).a;
}

fn surf_base_height(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> f32 {
    let lod = surf_lod(dx, dy, textureDimensions(t_sprite));
    return layer_luma(textureSampleLevel(t_sprite, s_sprite, uv, lod).rgb);
}

// The heights of this pixel's surface.
fn surf_heights(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, weights: vec3<f32>) -> SurfHeights {
    var h: SurfHeights;
    h.layered = layer_params.head.x > 0.5;
    if !h.layered {
        return h;
    }
    let head = layer_params.head;
    var w = textureSampleGrad(t_layer_mask, s_layer, uv * head.y + layer_params.shift.xy, dx * head.y, dy * head.y).rgb;
    if head.x > 1.5 {
        w = w * weights;
    }
    let on = vec3<f32>(step(0.5, layer_params.a[0].w), step(0.5, layer_params.a[1].w), step(0.5, layer_params.a[2].w));
    h.w = clamp(w, vec3<f32>(0.0), vec3<f32>(1.0)) * on;
    // `march_reads`: the two heaviest of the base's share and the slots.
    let all = vec4<f32>(1.0 - max(h.w.x, max(h.w.y, h.w.z)), h.w);
    var read = 0u;
    for (var n = 0u; n < 2u; n++) {
        var best = 4u;
        var most = 0.0;
        for (var i = 0u; i < 4u; i++) {
            let at = surf_component(all, i);
            if (read & (1u << i)) == 0u && at > most {
                best = i;
                most = at;
            }
        }
        if best < 4u {
            read |= 1u << best;
        }
    }
    h.reads = read;
    if (read & 1u) == 0u {
        h.at.x = surf_base_height(uv, dx, dy);
    }
    if (read & 2u) == 0u && on.x > 0.0 {
        h.at.y = surf_slot_height(0u, uv, dx, dy);
    }
    if (read & 4u) == 0u && on.y > 0.0 {
        h.at.z = surf_slot_height(1u, uv, dx, dy);
    }
    if (read & 8u) == 0u && on.z > 0.0 {
        h.at.w = surf_slot_height(2u, uv, dx, dy);
    }
    return h;
}

// (A vector is not indexed by a number of the run time: scratch memory.)
fn surf_component(v: vec4<f32>, i: u32) -> f32 {
    if i == 0u {
        return v.x;
    }
    if i == 1u {
        return v.y;
    }
    if i == 2u {
        return v.z;
    }
    return v.w;
}

// The surface's height at `uv`, 0..1.
fn surf_height_at(h: SurfHeights, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> f32 {
    if !h.layered {
        let lod = surf_lod(dx, dy, textureDimensions(t_surf_height));
        return textureSampleLevel(t_surf_height, s_surf, uv, lod).r;
    }
    var base = h.at.x;
    if (h.reads & 1u) != 0u {
        base = surf_base_height(uv, dx, dy);
    }
    var s = vec4<f32>(0.0, 0.0, 0.0, base);
    if layer_params.a[0].w > 0.5 {
        var t = h.at.y;
        if (h.reads & 2u) != 0u {
            t = surf_slot_height(0u, uv, dx, dy);
        }
        s = layer_over(s, vec4<f32>(0.0, 0.0, 0.0, t), h.w.x, layer_params.a[0], layer_params.b[0]);
    }
    if layer_params.a[1].w > 0.5 {
        var t = h.at.z;
        if (h.reads & 4u) != 0u {
            t = surf_slot_height(1u, uv, dx, dy);
        }
        s = layer_over(s, vec4<f32>(0.0, 0.0, 0.0, t), h.w.y, layer_params.a[1], layer_params.b[1]);
    }
    if layer_params.a[2].w > 0.5 {
        var t = h.at.w;
        if (h.reads & 8u) != 0u {
            t = surf_slot_height(2u, uv, dx, dy);
        }
        s = layer_over(s, vec4<f32>(0.0, 0.0, 0.0, t), h.w.z, layer_params.a[2], layer_params.b[2]);
    }
    return s.w;
}

// The view (or the sun) in the frame.
fn surf_in_frame(f: SurfFrame, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(v, f.t), dot(v, f.b), max(abs(dot(v, f.n)), SURF_MIN_VIEW_Z));
}

// How the coordinate moves per unit of the way down along `v`'s ray.
fn surf_along(f: SurfFrame, v: vec3<f32>, depth: f32) -> vec2<f32> {
    // (`t` and `b` are at a right angle only on a picture that is not
    // sheared: the ray's way is split between them, their dual basis.)
    let c = dot(f.t, f.b);
    let apart = max(1.0 - c * c, 1e-4);
    let split = vec2<f32>(v.x - c * v.y, v.y - c * v.x) / apart;
    return vec2<f32>(-split.x, split.y) * f.per_m * depth;
}

struct SurfHit {
    uv: vec2<f32>,
    // The ray's height there: 1 the face, 0 the deepest.
    height: f32,
    steps: u32,
    // How far past the flat face along the view ray.
    lift: f32,
};

// The march of the view ray from `uv`: `view` in the frame, `depth` already
// shrunk by the fade `t`.
fn surf_march(h: SurfHeights, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, f: SurfFrame, view: vec3<f32>, depth: f32, t: f32, level: u32) -> SurfHit {
    if level < 2u {
        // Offset limiting (Welsh 2004).
        let z = surf_height_at(h, uv, dx, dy);
        let d = surf_along(f, view, depth);
        return SurfHit(uv + d * (1.0 - z), z, 1u, (1.0 - z) * depth);
    }
    // `steps_for`.
    let most = surf_params.march.x;
    let want = ceil((most + (most * 0.25 - most) * clamp(view.z, 0.0, 1.0)) * (1.0 - t));
    let n = u32(clamp(want, 4.0, most));
    let full = surf_along(f, view, depth / view.z);
    var last = 0.0;
    // How far the surface lies under the ray at the last sample.
    var last_gap = 1.0 - surf_height_at(h, uv, dx, dy);
    var steps = 1u;
    var found = 0.0;
    if last_gap > 0.0 {
        for (var i = 1u; i <= 64u; i++) {
            if i > n {
                break;
            }
            let d = f32(i) / f32(n);
            let gap = (1.0 - surf_height_at(h, uv + full * d, dx, dy)) - d;
            steps += 1u;
            if gap <= 0.0 {
                // The secant between the two samples around the hit.
                found = last + (d - last) * (last_gap / max(last_gap - gap, 1e-6));
                break;
            }
            last = d;
            last_gap = gap;
            found = d;
        }
    }
    return SurfHit(uv + full * found, 1.0 - found, steps, found * depth / view.z);
}

// What of the sun reaches the point the march found (`self_shadow`).
fn surf_self_shadow(h: SurfHeights, hit: SurfHit, dx: vec2<f32>, dy: vec2<f32>, f: SurfFrame, to_sun: vec3<f32>, depth: f32, t: f32) -> f32 {
    let deep = 1.0 - hit.height;
    if !(deep > 0.0 && dot(f.n, to_sun) > 0.0) {
        return 1.0;
    }
    let sun = surf_in_frame(f, to_sun);
    let full = surf_along(f, sun, -depth / sun.z);
    let n = u32(surf_params.march.y);
    var over = 0.0;
    for (var k = 1u; k <= 8u; k++) {
        if k > n {
            break;
        }
        let rise = deep * f32(k) / f32(n);
        over = max(over, surf_height_at(h, hit.uv + full * rise, dx, dy) - (hit.height + rise));
    }
    return 1.0 - clamp(over * SURF_SHADOW_SHARPNESS, 0.0, 1.0) * (1.0 - t);
}

// Read the surface where the view ray meets it: `p.uv` and `p.world` move.
// `fade_of`.
fn surf_fade(dist: f32) -> f32 {
    return clamp((dist - surf_params.relief.z) * surf_params.relief.w, 0.0, 1.0);
}

fn surf_parallax(p: ptr<function, SurfPixel>, h: SurfHeights, dx: vec2<f32>, dy: vec2<f32>, f: SurfFrame, eye: vec3<f32>, to_sun: vec3<f32>) {
    let world = (*p).world;
    let to_eye = eye - world;
    let dist = length(to_eye);
    let t = surf_fade(dist);
    // Past the fade nothing of the march runs.
    if !(f.ok && t < 1.0 && dist > 1e-6) {
        return;
    }
    let maps = u32(surf_params.head.w + 0.5);
    let level = u32(surf_params.march.z + 0.5);
    let v = to_eye / dist;
    let depth = surf_params.relief.y * (1.0 - t);
    let hit = surf_march(h, (*p).uv, dx, dy, f, surf_in_frame(f, v), depth, t, level);
    (*p).uv = hit.uv;
    (*p).world = world - v * hit.lift;
    surf_lift = vec2<f32>(hit.lift, dist);
    surf_under = vec4<f32>(f.n, hit.lift * dot(v, f.n));
    surf_steps = hit.steps;
    let sun_long = dot(to_sun, to_sun);
    if (maps & SURF_SHADOW) != 0u && sun_long > 1e-8 {
        (*p).self_shadow = surf_self_shadow(h, hit, dx, dy, f, to_sun * inverseSqrt(sun_long), depth, t);
    }
}

// The depth of the point the pixel shows (`depth_after`), `d` its flat face's.
fn surf_depth(d: f32) -> f32 {
    if !(surf_lift.x > 0.0) {
        return d;
    }
    return 1.0 - (1.0 - d) / (1.0 + surf_lift.x / max(surf_lift.y, 1e-6));
}

// The steps view: black where no march ran, else red the count over 64.
fn surf_shown(c: vec4<f32>) -> vec4<f32> {
    if (u32(surf_params.head.w + 0.5) & SURF_STEPS_VIEW) == 0u {
        return c;
    }
    return vec4<f32>(surf_heat(surf_steps), c.a);
}

// A count's color: red is the count over 64 (a test reads it back), green
// what is left, black none.
fn surf_heat(count: u32) -> vec3<f32> {
    if count == 0u {
        return vec3<f32>(0.0);
    }
    let x = clamp(f32(count) / 64.0, 0.0, 1.0);
    return vec3<f32>(x, 1.0 - x, 0.0);
}

// Everything the maps say of a pixel. `n`: the interpolated normal, any
// length (zero for an unlit draw); `weights`: the vertex color that weighs
// the layers. `eye` and `to_sun` (toward the sun, any length) are for the
// parallax.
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
    // How far the fade has taken the march: 1 past its end (or with none),
    // where nothing of it runs and the surface is a flat one.
    var faded = 1.0;
    var heights: SurfHeights;
    if (maps & SURF_PARALLAX) != 0u {
        faded = surf_fade(length(eye - world));
        if faded < 1.0 {
            heights = surf_heights(uv, dx, dy, weights);
            surf_parallax(&p, heights, dx, dy, f, eye, to_sun);
        }
    }

    p.base = textureSampleGrad(t_sprite, s_sprite, p.uv, dx, dy);
    p.surf = vec4<f32>(p.base.rgb, 0.0);
    if layer_params.head.x > 0.5 {
        p.surf = surf_layered(p.uv, dx, dy, p.base, weights);
    } else if (maps & SURF_HEIGHT) != 0u {
        p.surf.w = textureSampleGrad(t_surf_height, s_surf, p.uv, dx, dy).r;
    }
    // A marched surface's tilt is not read off the screen's differences: they
    // cross the edges the march uncovers. Two samples of the height itself,
    // which give way to the differences as the march fades out. (Taken for
    // every pixel: a derivative needs its block.)
    var dh = vec2<f32>(dpdx(p.surf.w), dpdy(p.surf.w)) * surf_params.relief.x;
    if faded < 1.0 && surf_params.relief.x > 0.0 {
        let at = surf_height_at(heights, p.uv, dx, dy);
        let own = (vec2<f32>(surf_height_at(heights, p.uv + dx, dx, dy), surf_height_at(heights, p.uv + dy, dx, dy)) - at) * surf_params.relief.x;
        dh = mix(own, dh, faded);
    }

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
    surf_sun = p.self_shadow;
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
