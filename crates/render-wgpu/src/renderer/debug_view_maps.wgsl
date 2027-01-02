// A surface with maps (issue #365, ADR 0121) under a view: `surface.wgsl`,
// which goes before this, reads them as it does for the lit frame. (No view
// shows the shadow a height throws on itself, so the sun is left out.)

fn view_read(in: ViewVary, paint: vec4<f32>, scale: f32, mode: u32) -> ViewRead {
    // (A view shows the march whole: its vertex stage has no weight.)
    ground_weight = paint.a;
    let p = surf_pixel(in.uv, in.world, in.normal, vec4<f32>(paint.rgb, 1.0), in.eye, vec3<f32>(0.0));
    var r: ViewRead;
    r.color = p.surf.rgb;
    r.alpha = p.base.a;
    r.detail = surf_detail(p.uv, in.uv, scale).rgb;
    r.normal = p.normal;
    r.gloss = surf_or(p.gloss, f32(in.tag.x & 255u) / 255.0);
    r.metal = surf_or(p.metal, f32((in.tag.x >> 8u) & 255u) / 255.0);
    r.occlusion = p.occlusion;
    r.uv = p.uv;
    r.stretch = 1.0 + surf_lift.x / max(surf_lift.y, 1e-6);
    r.steps = surf_steps;
    let texels = vec2<f32>(textureDimensions(t_sprite));
    r.grid = vec4<f32>(dpdx(in.uv * texels), dpdy(in.uv * texels));
    r.textured = texels.x * texels.y > 1.5;
    return r;
}
