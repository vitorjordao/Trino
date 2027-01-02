// The views over the CPU T&L's screen-space triangles (debug_view.wgsl):
// `debug_view.rs`'s `ViewVertex`, one for each of the frame's `TriVertex`.

struct ViewTriIn {
    @location(0) pos: vec2<f32>,
    // The z-buffer's value, and the view depth it was made from.
    @location(1) depth: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) world: vec3<f32>,
    @location(4) normal: vec3<f32>,
    @location(5) base: vec4<f32>,
    @location(6) raw: vec4<f32>,
    @location(7) tag: vec2<u32>,
    // The texture's mode bits, the detail layer's UV scale.
    @location(8) tex: vec2<u32>,
    @location(9) tint: vec4<f32>,
    @location(10) eye: vec3<f32>,
    // A palette draw's number (`debug_view_palette.wgsl`).
    @location(11) flat: u32,
};

@vertex
fn vs_view(in: ViewTriIn, @builtin(vertex_index) index: u32) -> ViewVary {
    let ndc = vec2<f32>(
        in.pos.x / globals.screen.x * 2.0 - 1.0,
        1.0 - in.pos.y / globals.screen.y * 2.0,
    );
    var out: ViewVary;
    // (The view depth cancels in the divide: the z-buffer's value is the
    // frame's own, and everything else goes with perspective.)
    out.clip = vec4<f32>(ndc, in.depth.x, 1.0) * in.depth.y;
    out.uv = in.uv;
    out.view_z = in.depth.y;
    out.world = in.world;
    out.normal = in.normal;
    out.base = in.base;
    out.raw = in.raw;
    out.tag = in.tag;
    out.tex = vec2<f32>(f32(in.tex.y), f32(in.tex.x));
    out.corner = view_corner(index);
    out.tint = in.tint.rgb;
    out.eye = in.eye;
    return out;
}

// mode: 1 = point, 2 = held at the edge, 4 = a card.
fn view_texel(uv: vec2<f32>, mode: u32) -> vec4<f32> {
    let smooth_texel = textureSample(t_sprite, s_sprite, uv);
    if globals.look == 1u {
        if (mode & 4u) != 0u {
            return sample_3point(uv);
        }
        return sample_n64(t_sprite, uv, (mode & 1u) != 0u, (mode & 2u) != 0u);
    }
    return smooth_texel;
}

fn view_detail(uv: vec2<f32>, scale: f32, mode: u32) -> vec4<f32> {
    let d = detail_texel(uv, vec2<f32>(0.0, scale));
    if globals.look == 1u && scale > 0.0 {
        return sample_n64(t_detail, uv * scale, (mode & 1u) != 0u, false);
    }
    return d;
}
