// A surface with maps (issue #365, ADR 0121) under a view: `surface.wgsl`,
// which goes before this, reads them as it does for the lit frame. (No view
// shows the shadow a height throws on itself, so the sun is left out.)

fn view_read(in: ViewVary, paint: vec4<f32>, scale: f32, mode: u32) -> ViewRead {
    let p = surf_pixel(in.uv, in.world, in.normal, paint.rgb, in.eye, vec3<f32>(0.0));
    var r: ViewRead;
    r.color = p.surf.rgb;
    r.alpha = p.base.a;
    r.detail = surf_detail(p.uv, in.uv, scale).rgb;
    r.normal = p.normal;
    r.gloss = surf_or(p.gloss, f32(in.tag.x & 255u) / 255.0);
    r.metal = surf_or(p.metal, f32((in.tag.x >> 8u) & 255u) / 255.0);
    r.occlusion = p.occlusion;
    r.uv = p.uv;
    return r;
}
