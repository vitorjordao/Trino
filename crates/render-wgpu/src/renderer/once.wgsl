// A layer over a scene whose format has no alpha (once.rs, ADR 0090): what
// is drawn once per pixel (planar shadows, translucent outlined text) lands
// in a texture of its own, and one of these puts it over the scene, pixel
// for pixel. (`blend_decode` and `shadow_share` are blend.rs's own.)

@group(0) @binding(0) var t_from: texture_2d<f32>;

@vertex
fn vs_layer(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    // Fullscreen triangle.
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Over encoded values: both kinds.
@fragment
fn fs_layer(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(t_from, vec2<i32>(at.xy), 0);
    if c.a <= 0.0 {
        discard;
    }
    return c;
}

// Over linear light: text mixes there as every sprite does.
@fragment
fn fs_layer_text(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(t_from, vec2<i32>(at.xy), 0);
    if c.a <= 0.0 {
        discard;
    }
    return vec4<f32>(blend_decode(c.rgb), c.a);
}

// And a shadow keeps its share of the receiver's light (premultiplied).
@fragment
fn fs_layer_shadow(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(t_from, vec2<i32>(at.xy), 0);
    if c.a <= 0.0 {
        discard;
    }
    let kept = shadow_share(c.rgb, c.a);
    return vec4<f32>(kept.rgb, 1.0 - kept.a);
}
