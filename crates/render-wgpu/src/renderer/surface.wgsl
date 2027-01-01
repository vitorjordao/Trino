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
            let rg = textureSampleGrad(t_surf_normal, s_surf, p.uv, dx, dy).rg;
            slope = surf_map_gradient(rg, f, surf_params.head.x);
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
