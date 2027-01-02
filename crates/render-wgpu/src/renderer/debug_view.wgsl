// What a surface is made of, one thing at a time (issue #362, ADR 0119):
// `trino_core::debug_view::sample_value` is the reference of what each view
// writes. Appended to both modules that draw 3D (debug_view.rs), after
//   const VIEW: u32 = <the view's number in `DebugView`>;
// with `debug_view_tri.wgsl` (the CPU T&L's triangles) or
// `debug_view_mesh.wgsl` (the GPU T&L's meshes), which give the vertex stage
// and `view_texel`, `view_detail`: how that path reads the draw's textures,
// and with `debug_view_plain.wgsl` or `debug_view_maps.wgsl`, which give
// `view_read`: what the textures make of the surface, without maps (issue
// #365) and with them.
// The four floats go to a target of their own; `debug_view_show.wgsl` turns
// them into the picture.
//
// A new view: one function here, and its case in `view_value`.

struct ViewVary {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) view_z: f32,
    @location(2) world: vec3<f32>,
    // Zero on a surface that takes no light.
    @location(3) normal: vec3<f32>,
    // Vertex color x palette x tint; under the linear light the tint is apart.
    @location(4) base: vec4<f32>,
    // The vertex color as baked: a painted draw's layer weights.
    @location(5) raw: vec4<f32>,
    // x: gloss | metal << 8 | LOD slot << 16 | painted << 19 | water << 20
    // | water set << 21 | linear light << 24; y: draw call | its cut (cut.wgsl) << 19.
    @location(6) @interpolate(flat) tag: vec2<u32>,
    // x: the detail layer's UV scale, y: the texture's mode bits.
    @location(7) @interpolate(flat) tex: vec2<f32>,
    // 1 at the vertex each is named after, 0 at the other two.
    @location(8) corner: vec3<f32>,
    // The tint of a draw in linear light, else white.
    @location(9) @interpolate(flat) tint: vec3<f32>,
    // Where the camera is (a parallax is looked at from there).
    @location(10) @interpolate(flat) eye: vec3<f32>,
};

// What a draw's textures say of a pixel (`view_read`).
struct ViewRead {
    // The color under the layers, the texture's own alpha beside it.
    color: vec3<f32>,
    alpha: f32,
    detail: vec3<f32>,
    // The direction under every slope on it, of any length.
    normal: vec3<f32>,
    gloss: f32,
    metal: f32,
    occlusion: f32,
    // Where the textures were read.
    uv: vec2<f32>,
    // The distance to the point shown over the one to the face (a
    // parallax's; else 1).
    stretch: f32,
    // The samples a parallax's march took.
    steps: u32,
    // The base texture's step in texels per pixel (xy along x, zw along y),
    // and whether there is a texture (a white stand-in of one texel is none).
    grid: vec4<f32>,
    textured: bool,
};

// The surface at a pixel: what the views choose from.
struct ViewSurface {
    base: vec3<f32>,
    alpha: f32,
    normal: vec3<f32>,
    masks: vec3<f32>,
    depth: f32,
    gloss: f32,
    metal: f32,
    occlusion: f32,
    lod: f32,
    draw_call: u32,
    edge: f32,
    steps: u32,
    // Texels of the base texture per meter, and whether there is one.
    density: f32,
    textured: f32,
};

fn view_corner(index: u32) -> vec3<f32> {
    let k = index % 3u;
    return vec3<f32>(f32(k == 0u), f32(k == 1u), f32(k == 2u));
}

fn view_decode(v: vec3<f32>) -> vec3<f32> {
    let c = max(v, vec3<f32>(0.0));
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn view_encode(l: vec3<f32>) -> vec3<f32> {
    let c = max(l, vec3<f32>(0.0));
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

// Uniform control flow: it samples and takes derivatives.
fn view_surface(in: ViewVary) -> ViewSurface {
    let painted = (in.tag.x & 0x80000u) != 0u;
    let water = (in.tag.x & 0x100000u) != 0u;
    let scale = in.tex.x;
    let mode = u32(in.tex.y + 0.5);
    let paint = select(vec4<f32>(1.0), in.raw, painted);
    let r = view_read(in, paint, scale, mode);
    let fp = max(length(dpdx(in.world.xz)), length(dpdy(in.world.xz)));
    let control = textureSample(
        t_layer_mask,
        s_layer,
        r.uv * layer_params.head.y + layer_params.shift.xy,
    );
    let along_x = dpdx(in.uv);
    let along_y = dpdy(in.uv);
    // `texel_density::triangle`: how many texels a pixel's step covers over
    // how many meters. Both are linear in the surface, so perspective drops
    // out. A card has no texture here.
    let tx = r.grid.xy;
    let ty = r.grid.zw;
    let meters2 = length(cross(dpdx(in.world), dpdy(in.world)));
    let textured = r.textured && (mode & 4u) == 0u;
    // An edge 1.25 pixels wide at each side, whatever the triangle's size.
    let wide = max(fwidth(in.corner), vec3<f32>(1e-6));
    let off = in.corner / wide;

    var s: ViewSurface;
    s.textured = f32(textured);
    s.density = select(0.0, sqrt(abs(tx.x * ty.y - tx.y * ty.x) / meters2), textured && meters2 > 0.0);
    s.base = r.color * r.detail * in.base.rgb;
    if (in.tag.x & 0x1000000u) != 0u {
        // `debug_view::base_color`: what the linear light multiplies.
        let paint_light = view_decode(in.base.rgb) * view_decode(in.tint);
        s.base = view_encode(paint_light * view_decode(r.color) * view_decode(r.detail));
    }
    s.alpha = r.alpha * in.base.a * liquid_whole;
    if (mode & 4u) != 0u {
        // A card is cut by its texture alone.
        s.alpha = r.alpha;
    }
    s.normal = r.normal;
    s.masks = in.raw.rgb;
    if layer_params.head.x > 0.5 && layer_params.head.x < 2.5 {
        s.masks = control.rgb * paint.rgb;
    }
    s.depth = in.view_z * r.stretch;
    s.steps = r.steps;
    s.gloss = r.gloss;
    s.metal = r.metal;
    s.occlusion = r.occlusion;
    s.lod = f32((in.tag.x >> 16u) & 7u);
    s.draw_call = in.tag.y & 0x7FFFFu;
    s.edge = 1.0 - clamp(min(off.x, min(off.y, off.z)) - 0.25, 0.0, 1.0);
    if water {
        let si = (in.tag.x >> 21u) & 7u;
        let ws = &water_sets.sets[si];
        // The two flowing layers, half and half.
        let flowing = water_detail_uv(in.uv, scale, (*ws).detail.yz);
        let over = textureSampleGrad(
            t_detail,
            s_detail,
            flowing,
            along_x * scale,
            along_y * scale,
        );
        s.base = in.base.rgb * select(r.color, mix(r.color, over.rgb, 0.5), scale > 0.0);
        s.alpha = 1.0;
        s.gloss = (*ws).amp.w;
        let g = water_gradient(si, in.world.xz, fp);
        s.normal = vec3<f32>(-g.x, 1.0, -g.y);
    }
    return s;
}

fn view_base(s: ViewSurface) -> vec3<f32> {
    return clamp(s.base, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn view_normals(s: ViewSurface) -> vec3<f32> {
    let len2 = dot(s.normal, s.normal);
    if len2 < 1e-8 {
        return vec3<f32>(0.0);
    }
    return s.normal * inverseSqrt(len2);
}

// `depth_value`: whole meters, steps of 1/1024, what is left of a step.
fn view_depth(s: ViewSurface) -> vec3<f32> {
    let z = max(s.depth, 0.0);
    let steps = (z - floor(z)) * 1024.0;
    return vec3<f32>(floor(z), floor(steps) / 1024.0, steps - floor(steps));
}

fn view_gloss(s: ViewSurface) -> vec3<f32> {
    return vec3<f32>(clamp(s.gloss, 0.0, 1.0), 0.0, 0.0);
}

fn view_metal(s: ViewSurface) -> vec3<f32> {
    return vec3<f32>(s.metal, 0.0, 0.0);
}

// (The screen's occlusion is multiplied over it: debug_view.rs.)
fn view_occlusion(s: ViewSurface) -> vec3<f32> {
    return vec3<f32>(s.occlusion, 0.0, 0.0);
}

fn view_masks(s: ViewSurface) -> vec3<f32> {
    return clamp(s.masks, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn view_lod(s: ViewSurface) -> vec3<f32> {
    return vec3<f32>(s.lod, 0.0, 0.0);
}

fn view_batches(s: ViewSurface) -> vec3<f32> {
    return vec3<f32>(f32(s.draw_call & 1023u), f32(s.draw_call >> 10u), 0.0);
}

fn view_overdraw(s: ViewSurface) -> vec3<f32> {
    return vec3<f32>(1.0, 0.0, 0.0);
}

fn view_wire(s: ViewSurface) -> vec3<f32> {
    return vec3<f32>(s.edge, 0.0, 0.0);
}

fn view_steps(s: ViewSurface) -> vec3<f32> {
    return vec3<f32>(f32(s.steps), 0.0, 0.0);
}

// `density_value`.
fn view_density(s: ViewSurface) -> vec3<f32> {
    if s.textured < 0.5 {
        return vec3<f32>(0.0);
    }
    if s.density <= 0.0 {
        return vec3<f32>(0.0, 2.0, 0.0);
    }
    let l = min(log2(s.density), 127.0);
    return vec3<f32>(floor(l), 1.0, l - floor(l));
}

fn view_value(s: ViewSurface) -> vec3<f32> {
    switch VIEW {
        case 1u: { return view_base(s); }
        case 2u: { return view_normals(s); }
        case 3u: { return view_depth(s); }
        case 4u: { return view_gloss(s); }
        case 5u: { return view_metal(s); }
        case 6u: { return view_occlusion(s); }
        case 7u: { return view_masks(s); }
        case 8u: { return view_lod(s); }
        case 9u: { return view_batches(s); }
        case 10u: { return view_overdraw(s); }
        case 11u: { return view_wire(s); }
        case 12u: { return view_steps(s); }
        case 13u: { return view_density(s); }
        default: { return vec3<f32>(0.0); }
    }
}

// What the draw's pipeline cuts, the other level's pixels in a change of
// detail too: nothing of an opaque draw, and under a tenth of one that blends
// (what hardly shows is not there).
fn view_cuts(in: ViewVary, s: ViewSurface) -> bool {
    return cut_out(s.alpha, in.tag.y >> 19u, in.clip.xy);
}

@fragment
fn fs_view(in: ViewVary) -> @location(0) vec4<f32> {
    let s = view_surface(in);
    if view_cuts(in, s) {
        discard;
    }
    return vec4<f32>(view_value(s), 1.0);
}

// Every fragment adds itself, cut or not: it was shaded.
@fragment
fn fs_view_count(in: ViewVary) -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 0.0, 0.0, 1.0);
}
