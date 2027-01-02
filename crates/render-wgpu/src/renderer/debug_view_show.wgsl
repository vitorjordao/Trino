// A view's values on the screen (`trino_core::debug_view::view_color`).
// The palettes are the core's tables, written before this file by
// debug_view.rs: `lod_palette(i)` and `heat_palette(i)`.

struct Show {
    // x: `ViewKind::id`, y: the count that is full.
    kind: vec4<u32>,
    // x, y: the depth's range in meters; z, w: the density's target in texels
    // per meter and its tolerance.
    range: vec4<f32>,
    background: vec4<f32>,
    line: vec4<f32>,
};

@group(0) @binding(0) var t_value: texture_2d<f32>;
@group(0) @binding(1) var<uniform> show: Show;

@vertex
fn vs_show(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

// `batch_color`.
fn draw_call_color(id: u32) -> vec3<f32> {
    let hue = f32(((id + 1u) * 0x9E3779B9u) >> 8u) / 16777216.0;
    let s = select(0.56, 0.72, (id & 1u) == 0u);
    let v = select(0.76, 0.92, (id & 2u) == 0u);
    let x = abs(fract(vec3<f32>(hue) + vec3<f32>(0.0, 2.0, 1.0) / 3.0) * 6.0 - 3.0);
    return v * (1.0 - s * (1.0 - clamp(x - 1.0, vec3<f32>(0.0), vec3<f32>(1.0))));
}

// `texel_density::view_color`, byte for byte.
fn density_color(px: f32, goal: f32, tolerance: f32) -> vec3<f32> {
    let low = goal * (1.0 - tolerance);
    let high = goal * (1.0 + tolerance);
    var end = ON_TARGET;
    var t = 0.0;
    if goal > 0.0 && px < low {
        end = UNDER;
        t = density_ramp(low - px, low - goal * 0.25);
    } else if goal > 0.0 && px > high {
        end = OVER;
        t = density_ramp(px - high, goal * 4.0 - high);
    }
    return floor(ON_TARGET + (end - ON_TARGET) * t + 0.5) / 255.0;
}

fn density_ramp(d: f32, span: f32) -> f32 {
    if span > 0.0 {
        return clamp(d / span, 0.0, 1.0);
    }
    return 1.0;
}

@fragment
fn fs_show(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let v = textureLoad(t_value, vec2<i32>(at.xy), 0);
    let kind = show.kind.x;
    if kind == 8u {
        // Edges, over the lit frame.
        return vec4<f32>(show.line.rgb, clamp(v.x * v.w, 0.0, 1.0));
    }
    if v.w <= 0.0 {
        return show.background;
    }
    var c = v.rgb;
    if kind == 2u {
        c = v.rgb * 0.5 + 0.5;
    } else if kind == 3u {
        let meters = v.x + (v.y + v.z / 1024.0);
        let span = max(show.range.y - show.range.x, 1e-6);
        c = vec3<f32>(1.0 - clamp((meters - show.range.x) / span, 0.0, 1.0));
    } else if kind == 4u {
        c = vec3<f32>(v.x);
    } else if kind == 5u {
        c = lod_palette(u32(v.x + 0.5));
    } else if kind == 6u {
        c = draw_call_color(u32(v.x + 0.5) + (u32(v.y + 0.5) << 10u));
    } else if kind == 7u {
        c = heat_palette(u32(v.x / f32(max(show.kind.y, 1u)) * 16.0 + 0.5));
    } else if kind == 9u {
        // `density_of`.
        if v.y < 0.5 {
            c = NO_TEXTURE / 255.0;
        } else {
            let px = select(exp2(v.x + v.z), 0.0, v.y > 1.5);
            c = density_color(px, show.range.z, show.range.w);
        }
    }
    return vec4<f32>(c, 1.0);
}
