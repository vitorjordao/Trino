// A palette draw (issue #367, ADR 0123) under a view: `palette.wgsl`, which
// goes before this, reads it as it does for the lit frame. Its corners'
// weights, dirt and occlusion come in `ViewVary::raw` and its surfaces'
// number in `ViewVary::tex.x`.
//
// A palette has no base texture of its own (the draw's is the white texel):
// its density is that of the array's layer that counts most at the pixel, at
// that surface's tiling.

fn view_read(in: ViewVary, paint: vec4<f32>, scale: f32, mode: u32) -> ViewRead {
    let flat_number = u32(round(in.tex.x));
    let p = pal_pixel(in.uv, in.world, in.normal, in.raw, flat_number, in.eye, vec3<f32>(0.0));
    var r: ViewRead;
    r.color = p.surf.rgb;
    r.alpha = 1.0;
    r.detail = vec3<f32>(1.0);
    r.normal = p.normal;
    r.gloss = surf_or(p.gloss, f32(in.tag.x & 255u) / 255.0);
    r.metal = f32((in.tag.x >> 8u) & 255u) / 255.0;
    r.occlusion = p.occlusion;
    r.uv = p.uv;
    r.stretch = 1.0 + surf_lift.x / max(surf_lift.y, 1e-6);
    r.steps = surf_steps;
    r.grid = pal_grid * vec2<f32>(textureDimensions(t_pal_color)).xyxy;
    r.textured = true;
    return r;
}
