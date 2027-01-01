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

// The fourth slot's picture (`SurfaceLayers::fourth`).
@group(1) @binding(14) var t_layer3: texture_2d<f32>;

// A pixel as the slots read it: on the UVs or in the world.
struct SurfHere {
    uv: vec2<f32>,
    dx: vec2<f32>,
    dy: vec2<f32>,
    world: vec3<f32>,
    dpx: vec3<f32>,
    dpy: vec3<f32>,
    n: vec3<f32>,
};

// Where one slot reads (`SurfaceLayer::samples`): three places with their
// rates of change, and the weight of each.
struct SurfReads {
    at0: vec2<f32>,
    x0: vec2<f32>,
    y0: vec2<f32>,
    at1: vec2<f32>,
    x1: vec2<f32>,
    y1: vec2<f32>,
    at2: vec2<f32>,
    x2: vec2<f32>,
    y2: vec2<f32>,
    w: vec3<f32>,
};

// `kind`: `Projection::code`.
fn surf_reads(kind: f32, h: SurfHere) -> SurfReads {
    var r: SurfReads;
    r.at0 = h.uv;
    r.x0 = h.dx;
    r.y0 = h.dy;
    r.w = vec3<f32>(1.0, 0.0, 0.0);
    if kind > 1.5 {
        let flip = vec2<f32>(1.0, -1.0);
        r.at0 = h.world.zy * flip;
        r.x0 = h.dpx.zy * flip;
        r.y0 = h.dpy.zy * flip;
        r.at1 = h.world.xz;
        r.x1 = h.dpx.xz;
        r.y1 = h.dpy.xz;
        r.at2 = h.world.xy * flip;
        r.x2 = h.dpx.xy * flip;
        r.y2 = h.dpy.xy * flip;
        let n2 = dot(h.n, h.n);
        let u = h.n * inverseSqrt(max(n2, 1e-12));
        let p = u * u;
        let w = p * p;
        let sum = w.x + w.y + w.z;
        r.w = select(vec3<f32>(0.0, 1.0, 0.0), w / max(sum, 1e-12), sum > 1e-12);
    } else if kind > 0.5 {
        r.at0 = h.world.xz;
        r.x0 = h.dpx.xz;
        r.y0 = h.dpy.xz;
    }
    return r;
}

// `layered` at a place whose rates of change are given: the color and the
// blended height.
fn surf_layered(here: SurfHere, base: vec4<f32>, weights: vec4<f32>) -> vec4<f32> {
    let uv = here.uv;
    let dx = here.dx;
    let dy = here.dy;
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
        w = w * weights.rgb;
    }
    let a = layer_params.a;
    let b = layer_params.b;
    var s = vec4<f32>(rgb, layer_luma(rgb));
    if a[0].w > 0.5 {
        let r = surf_reads(surf_params.proj[0], here);
        // A projected picture lies still: no scroll.
        let shift = select(b[0].yz, vec2<f32>(0.0), surf_params.proj[0] > 0.5);
        var t = textureSampleGrad(t_layer0, s_layer, layer_uv(r.at0, a[0]) + shift, layer_uv(r.x0, a[0]), layer_uv(r.y0, a[0]));
        if surf_params.proj[0] > 1.5 {
            t = t * r.w.x
                + textureSampleGrad(t_layer0, s_layer, layer_uv(r.at1, a[0]), layer_uv(r.x1, a[0]), layer_uv(r.y1, a[0])) * r.w.y
                + textureSampleGrad(t_layer0, s_layer, layer_uv(r.at2, a[0]), layer_uv(r.x2, a[0]), layer_uv(r.y2, a[0])) * r.w.z;
        }
        s = layer_over(s, t, w.r, a[0], b[0]);
    }
    if a[1].w > 0.5 {
        let r = surf_reads(surf_params.proj[1], here);
        // A projected picture lies still: no scroll.
        let shift = select(b[1].yz, vec2<f32>(0.0), surf_params.proj[1] > 0.5);
        var t = textureSampleGrad(t_layer1, s_layer, layer_uv(r.at0, a[1]) + shift, layer_uv(r.x0, a[1]), layer_uv(r.y0, a[1]));
        if surf_params.proj[1] > 1.5 {
            t = t * r.w.x
                + textureSampleGrad(t_layer1, s_layer, layer_uv(r.at1, a[1]), layer_uv(r.x1, a[1]), layer_uv(r.y1, a[1])) * r.w.y
                + textureSampleGrad(t_layer1, s_layer, layer_uv(r.at2, a[1]), layer_uv(r.x2, a[1]), layer_uv(r.y2, a[1])) * r.w.z;
        }
        s = layer_over(s, t, w.g, a[1], b[1]);
    }
    if a[2].w > 0.5 {
        let r = surf_reads(surf_params.proj[2], here);
        // A projected picture lies still: no scroll.
        let shift = select(b[2].yz, vec2<f32>(0.0), surf_params.proj[2] > 0.5);
        var t = textureSampleGrad(t_layer2, s_layer, layer_uv(r.at0, a[2]) + shift, layer_uv(r.x0, a[2]), layer_uv(r.y0, a[2]));
        if surf_params.proj[2] > 1.5 {
            t = t * r.w.x
                + textureSampleGrad(t_layer2, s_layer, layer_uv(r.at1, a[2]), layer_uv(r.x1, a[2]), layer_uv(r.y1, a[2])) * r.w.y
                + textureSampleGrad(t_layer2, s_layer, layer_uv(r.at2, a[2]), layer_uv(r.x2, a[2]), layer_uv(r.y2, a[2])) * r.w.z;
        }
        s = layer_over(s, t, w.b, a[2], b[2]);
    }
    var w3 = select(m.a, 1.0, head.w > 0.5);
    if head.x > 1.5 {
        w3 *= weights.a;
    }
    if layer_params.liquid[2].w > 0.5 {
        let r = surf_reads(surf_params.proj[3], here);
        // A projected picture lies still: no scroll.
        let shift = select(layer_params.liquid[3].yz, vec2<f32>(0.0), surf_params.proj[3] > 0.5);
        var t = textureSampleGrad(t_layer3, s_layer, layer_uv(r.at0, layer_params.liquid[2]) + shift, layer_uv(r.x0, layer_params.liquid[2]), layer_uv(r.y0, layer_params.liquid[2]));
        if surf_params.proj[3] > 1.5 {
            t = t * r.w.x
                + textureSampleGrad(t_layer3, s_layer, layer_uv(r.at1, layer_params.liquid[2]), layer_uv(r.x1, layer_params.liquid[2]), layer_uv(r.y1, layer_params.liquid[2])) * r.w.y
                + textureSampleGrad(t_layer3, s_layer, layer_uv(r.at2, layer_params.liquid[2]), layer_uv(r.x2, layer_params.liquid[2]), layer_uv(r.y2, layer_params.liquid[2])) * r.w.z;
        }
        s = layer_over(s, t, w3, layer_params.liquid[2], layer_params.liquid[3]);
    }
    return s;
}

// What the march reads heights from (`surface_common.wgsl`'s `surf_march`).
// The three first slots, by the mesh's UV: a fourth or a projected slot has
// no march (`SurfUniform::of`).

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

// Everything the maps say of a pixel. `n`: the interpolated normal, any
// length (zero for an unlit draw); `weights`: the vertex color that weighs
// the layers. `eye` and `to_sun` are for the parallax.
//
// Derivatives first, of the coordinates as they come: call it at the top of
// the fragment. Every texture is then read with them.
fn surf_pixel(uv: vec2<f32>, world: vec3<f32>, n: vec3<f32>, weights: vec4<f32>, eye: vec3<f32>, to_sun: vec3<f32>) -> SurfPixel {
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
            heights = surf_heights(uv, dx, dy, weights.rgb);
            surf_parallax(&p, heights, dx, dy, f, eye, to_sun);
        }
    }

    p.base = textureSampleGrad(t_sprite, s_sprite, p.uv, dx, dy);
    p.surf = vec4<f32>(p.base.rgb, 0.0);
    if layer_params.head.x > 0.5 {
        // (`world` and its rates: where the projected slots lie.)
        let here = SurfHere(p.uv, dx, dy, p.world, dpx, dpy, n);
        p.surf = surf_layered(here, p.base, weights);
        // The waterline, kept where a liquid's rows are (`LayerUniform::tide`).
        let tide = layer_params.liquid[0];
        if tide.y > 0.5 {
            surf_wet = smoothstep(-0.025, 0.025, tide.x - p.world.y);
            p.surf = vec4<f32>(p.surf.rgb * (1.0 - 0.45 * surf_wet), p.surf.w);
        }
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
    surf_sun = p.self_shadow;
    return p;
}
