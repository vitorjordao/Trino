// The linear tier's vertex stage for the CPU T&L path's triangles: the lit
// vertex (batch.rs::TriVertex) with the draw's surface in the fields the
// per-vertex light would fill: color = the tint and the vertex's alpha,
// base = the vertex color after the palette, tex.x = the emissive (RGB8,
// exact in an f32).

@vertex
fn vs_tri_linear(in: LitIn) -> LinOut {
    let ndc = vec2<f32>(
        in.pos.x / globals.screen.x * 2.0 - 1.0,
        1.0 - in.pos.y / globals.screen.y * 2.0,
    );
    let glow = u32(in.tex.x + 0.5);
    var out: LinOut;
    out.clip = vec4<f32>(ndc, in.depth, 1.0) * in.w;
    out.uv = vec3<f32>(in.uv, in.tex.y);
    out.world = in.world;
    out.normal = in.normal;
    out.base = vec4<f32>(in.base.rgb, in.color.a);
    out.tint = vec4<f32>(in.color.rgb, in.gloss);
    out.glow = vec4<f32>(
        vec3<f32>(vec3<u32>(glow & 255u, (glow >> 8u) & 255u, (glow >> 16u) & 255u)) / 255.0,
        in.light_set,
    );
    return out;
}
