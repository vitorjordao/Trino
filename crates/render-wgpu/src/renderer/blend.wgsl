// Linear blending's two copies (blend.rs, issue #238, ADR 0068): the
// picture into the linear target before a run of linear draws, and back
// after it. Pixel for pixel (`textureLoad` at the fragment's own place), so
// a target drawn only in its corner (dynamic resolution) copies its corner.
// The decode is the twins' own (`blend_decode`, appended by blend.rs).

@group(0) @binding(0) var t_from: texture_2d<f32>;

@vertex
fn vs_copy(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    // Fullscreen triangle.
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Linear light back to the encoded values the picture holds; past 1 in the
// post stack's scene.
fn blend_encode(l: vec3<f32>) -> vec3<f32> {
    let c = max(l, vec3<f32>(0.0));
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

@fragment
fn fs_to_linear(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(t_from, vec2<i32>(at.xy), 0);
    return vec4<f32>(blend_decode(c.rgb), c.a);
}

@fragment
fn fs_to_encoded(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(t_from, vec2<i32>(at.xy), 0);
    return vec4<f32>(blend_encode(c.rgb), c.a);
}
