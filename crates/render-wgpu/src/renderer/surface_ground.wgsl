// What a surface whose slots make a ground reads past `surface.wgsl` (#188):
// appended to the modules of those alone (`Fill::Ground`), so a surface of
// three slots by the mesh's UV links none of it.

// The fourth slot's picture (`SurfaceLayers::fourth`).
@group(1) @binding(14) var t_layer3: texture_2d<f32>;

// The fourth slot's weight at the vertex (its color's alpha).
var<private> ground_weight: f32 = 1.0;
// How far this pixel is under the frame's waterline
// (`trino_core::layers::wetness`).
var<private> surf_wet: f32 = 0.0;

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

// `surf_layered` of the ground a surface's slots make (#188): a slot may lie
// in the world (`surf_reads`), a fourth one over the three (weighed by
// `ground_weight`), and the waterline over them all.
fn ground_layered(here: SurfHere, base: vec4<f32>, weights: vec3<f32>) -> vec4<f32> {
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
        w = w * weights;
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
        w3 *= ground_weight;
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
    // The waterline, kept where a liquid's rows are (`LayerUniform::tide`).
    let tide = layer_params.liquid[0];
    if tide.y > 0.5 {
        surf_wet = smoothstep(-0.025, 0.025, tide.x - here.world.y);
        s = vec4<f32>(s.rgb * (1.0 - 0.45 * surf_wet), s.w);
    }
    return s;
}
