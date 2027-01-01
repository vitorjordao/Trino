// A palette draw (issue #367, ADR 0123) under a view: `palette.wgsl`, which
// goes before this, reads it as it does for the lit frame. Its corners'
// weights, dirt and occlusion come in `ViewVary::raw` and its surfaces'
// number in `ViewVary::tex.x`.

fn view_read(in: ViewVary, paint: vec4<f32>, scale: f32, mode: u32) -> ViewRead {
    let p = pal_pixel(in.uv, in.world, in.normal, in.raw, u32(in.tex.x + 0.5));
    var r: ViewRead;
    r.color = p.surf.rgb;
    r.alpha = 1.0;
    r.detail = vec3<f32>(1.0);
    r.normal = p.normal;
    r.gloss = surf_or(p.gloss, f32(in.tag.x & 255u) / 255.0);
    r.metal = f32((in.tag.x >> 8u) & 255u) / 255.0;
    r.occlusion = p.occlusion;
    r.uv = in.uv;
    return r;
}
