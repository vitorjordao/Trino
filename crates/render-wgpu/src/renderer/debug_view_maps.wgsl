// A surface with maps (issue #365, ADR 0121) under a view: `surface.wgsl`,
// which goes before this, reads them as it does for the lit frame. (No view
// shows the shadow a height throws on itself, so the sun is left out.)

fn view_read(in: ViewVary, paint: vec4<f32>, scale: f32, mode: u32) -> ViewRead {
    // (A view shows the march whole: its vertex stage has no weight.)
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
    return r;
}

// A surface that writes the depth of what it shows (a parallax's
// `write_depth`) writes it under a view too: what stands in it is hidden, and
// counted, as in the lit frame.
struct ViewDeep {
    @location(0) value: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

@fragment
fn fs_view_deep(in: ViewVary) -> ViewDeep {
    let s = view_surface(in);
    if view_cuts(in, s) {
        discard;
    }
    return ViewDeep(vec4<f32>(view_value(s), 1.0), surf_depth(in.clip.z));
}

@fragment
fn fs_view_count_deep(in: ViewVary) -> ViewDeep {
    let s = view_surface(in);
    return ViewDeep(vec4<f32>(1.0, 0.0, 0.0, 1.0), surf_depth(in.clip.z));
}
