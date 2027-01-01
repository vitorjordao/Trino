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
