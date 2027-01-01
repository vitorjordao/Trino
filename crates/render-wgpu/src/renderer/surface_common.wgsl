
// ---------------------------------------------------------------------------
// What the surfaces with maps (`surface.wgsl`) and the palettes
// (`palette.wgsl`) share: the pixel they give the patched modules, the
// directions of a texture on it, the parallax's march (issue #366, ADR 0122)
// and the base tier's light. The march reads heights through each one's own
// `SurfHeights` and `surf_height_at`.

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

const SURF_PARALLAX: u32 = 8u;
const SURF_SHADOW: u32 = 16u;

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

// --- parallax -----------------------------------------------------------
// `trino_core::surface_set` is the reference: `march`, `self_shadow`,
// `march_reads`, `march_height`, `steps_for`, `depth_after`.

// The mip level of a height read, from the pixel's own derivatives: the
// march reads at a level (`textureSampleLevel`), which costs a fraction of a
// read with derivatives, and takes the longer axis.
fn surf_lod(dx: vec2<f32>, dy: vec2<f32>, size: vec2<u32>) -> f32 {
    let d = vec2<f32>(size);
    let x = dx * d;
    let y = dy * d;
    return 0.5 * log2(max(max(dot(x, x), dot(y, y)), 1.0));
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
