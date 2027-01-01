// The linear tier's vertex stage for the CPU T&L path's triangles: the lit
// vertex (batch.rs::TriVertex) with the draw's surface in the fields the
// per-vertex light would fill: color = the tint and the vertex's alpha,
// base = the vertex color after the palette, tex = the emissive's R and G,
// the detail layer's scale and the emissive's B, a byte each; the emissive's
// strength is where base's alpha would be.

@vertex
fn vs_tri_linear(in: LitIn) -> LinOut {
    let ndc = vec2<f32>(
        in.pos.x / globals.screen.x * 2.0 - 1.0,
        1.0 - in.pos.y / globals.screen.y * 2.0,
    );
    var out: LinOut;
    out.clip = vec4<f32>(ndc, in.depth, 1.0) * in.w;
    out.uv = in.uv;
    out.world = in.world;
    out.normal = in.normal;
    out.base = vec4<f32>(in.base.rgb, in.color.a);
    // (A cutout draw's gloss has twice what it leaves out added, `cut_out`.)
    let cut = floor(in.gloss * 0.5);
    out.tint = vec4<f32>(
        in.color.rgb,
        lin_gloss_detail(in.gloss - cut * 2.0, f32(in.tex.y & 255u), u32(cut)),
    );
    out.glow = vec4<f32>(
        // Strength first, then the decode (`trino_core::lit::emission`).
        lin_decode(
            vec3<f32>(vec3<u32>(in.tex.x & 255u, in.tex.x >> 8u, in.tex.y >> 8u)) / 255.0
                * in.base.w,
        ),
        in.light_set + lin_cut_high(u32(cut)),
    );
    out.weights = in.weights;
    return out;
}
