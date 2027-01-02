// The debug view's color of each cascade: red, green, blue, yellow.
fn cascade_color(k: u32) -> vec3<f32> {
    var colors = vec3<f32>(1.0, 0.25, 0.25);
    if k == 1u {
        colors = vec3<f32>(0.25, 1.0, 0.25);
    } else if k == 2u {
        colors = vec3<f32>(0.3, 0.45, 1.0);
    } else if k == 3u {
        colors = vec3<f32>(1.0, 0.9, 0.2);
    }
    return colors;
}
