// A surface without maps (debug_view.wgsl): its texture, its layers or its
// liquid, its detail layer, and the gloss and the metal of the whole draw.

fn view_read(in: ViewVary, paint: vec4<f32>, scale: f32, mode: u32) -> ViewRead {
    let texel = view_texel(in.uv, mode);
    let surf = layered(in.uv, texel, paint, in.world);
    var r: ViewRead;
    r.color = surf.rgb;
    r.alpha = texel.a;
    r.detail = view_detail(in.uv, scale, mode).rgb;
    r.normal = layer_relief(in.normal, in.world, surf.w);
    if liquid_at.w > 0.5 && dot(r.normal, r.normal) > 1e-8 {
        // What a liquid's highlights read.
        r.normal = liquid_normal(normalize(r.normal));
    }
    r.gloss = liquid_gloss(f32(in.tag.x & 255u) / 255.0);
    r.metal = f32((in.tag.x >> 8u) & 255u) / 255.0;
    r.occlusion = 1.0;
    r.uv = in.uv;
    r.stretch = 1.0;
    r.steps = 0u;
    let texels = vec2<f32>(textureDimensions(t_sprite));
    r.grid = vec4<f32>(dpdx(in.uv * texels), dpdy(in.uv * texels));
    r.textured = texels.x * texels.y > 1.5;
    return r;
}
