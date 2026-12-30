// Shared toon ramp helper (issue #400, ADR 0115): appended to the toon shader
// modules (`toon.rs`). Reads the ramp parameters from `layer_params` (group 1,
// binding 9, with `head = 0` so `layers.wgsl` leaves base texels and normals
// untouched):
//   b[0].x = threshold `at` (0..=1)
//   b[0].y = half-width `soft` (>= 0)
//   b[0].z = 1 when per-vertex `_RAMP` bias applies
//   a[0].rgb = encoded shadow tint `shade` (base tier)
//   a[1].rgb = linear shadow tint `shade` (linear-light tier)
//   a[2].rgb = base-tier fog color (a[2].w = 1 when fog is on)

fn toon_ramp_mix(diffuse: f32, bias_u: f32) -> f32 {
    var at = layer_params.b[0].x;
    if layer_params.b[0].z > 0.5 {
        at -= (bias_u * 255.0 - 128.0) / 128.0;
    }
    let soft = max(layer_params.b[0].y, 0.0);
    if soft <= 0.0 {
        return select(0.0, 1.0, diffuse >= at);
    }
    return smoothstep(at - soft, at + soft, diffuse);
}
