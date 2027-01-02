// The sun's map in cascades, read by the linear tier (ADR 0135): appended to
// linear.wgsl, whose `SunMap` gets `count`, `paint` and `cascades` and whose
// `sun_visible` takes the name `sun_visible_one` (linear.rs, `cascades_on`).
// The reference is `trino_core::shadow_cascades::CascadeLookup`.

struct SunCascade {
    // World to this map: x, y -1..1, z 0..1 from the light.
    map0: vec4<f32>,
    map1: vec4<f32>,
    map2: vec4<f32>,
    // Offset along the normal (world), depth bias, tap spacing (tile uv),
    // `ShadowLookup::across`.
    look: vec4<f32>,
    // x, y: unused here (contact hardening, the base tier's), z: the view
    // depth it ends at, w: the one from which the cascade before mixes it in.
    span: vec4<f32>,
    // Its tile of the atlas: origin and size, uv.
    tile: vec4<f32>,
};

// The debug view's color of the pixel's cascade; w: 1 once it has one.
var<private> sun_paint: vec4<f32>;

// How much of the sun cascade `k` finds blocked at `world`; the last map also
// fades out toward its edge, as one map does. -1: outside its box.
fn sun_cascade(k: u32, world: vec3<f32>, n: vec3<f32>, ndl: f32) -> f32 {
    let s = &sun_map.cascades[k];
    let q = vec4<f32>(world + n * ((*s).look.x * (2.0 - ndl)), 1.0);
    let m = vec3<f32>(dot((*s).map0, q), dot((*s).map1, q), dot((*s).map2, q));
    let edge = max(abs(m.x), abs(m.y));
    if edge >= 1.0 || m.z >= 1.0 {
        return -1.0;
    }
    let tile = (*s).tile;
    let uv = vec2<f32>(m.x * 0.5 + 0.5, 0.5 - m.y * 0.5);
    let side = u32(sun_map.taps.x + 0.5);
    let half_side = (f32(side) - 1.0) * 0.5;
    // A texel of one tile, uv.
    let texel = sun_map.taps.w;
    let spacing = (*s).look.z;
    let slope = abs(vec2<f32>(dot((*s).map0.xyz, n), dot((*s).map1.xyz, n)));
    let reach = half_side * spacing + texel;
    let gain = reach * (slope.x + slope.y) - 1.5 * texel * max(slope.x, slope.y);
    let reference = m.z - (*s).look.y - (*s).look.w * gain / max(ndl, 0.01);
    var lit = 0.0;
    for (var j = 0u; j < side; j = j + 1u) {
        for (var i = 0u; i < side; i = i + 1u) {
            let o = (vec2<f32>(f32(i), f32(j)) - vec2<f32>(half_side, half_side)) * spacing;
            let t = clamp(uv + o, vec2<f32>(0.5 * texel), vec2<f32>(1.0 - 0.5 * texel));
            lit = lit + textureSampleCompareLevel(
                t_sun_map, s_sun_map, tile.xy + t * tile.zw, reference);
        }
    }
    var blocked = 1.0 - lit / f32(side * side);
    if k + 1u == sun_map.count {
        blocked = blocked * (1.0 - smoothstep(0.9, 1.0, edge));
    }
    return blocked;
}

// Cascade `k`'s answer, or that of the first after it whose box holds the
// point.
fn sun_from(k: u32, world: vec3<f32>, n: vec3<f32>, ndl: f32) -> f32 {
    for (var i = k; i < sun_map.count; i = i + 1u) {
        let b = sun_cascade(i, world, n, ndl);
        // (Not `>= 0.0`: see `cascade_from`.)
        if b > -0.5 {
            return b;
        }
    }
    return 0.0;
}

// `CascadeLookup::visibility`: how much of the sun reaches the point.
fn sun_visible(world: vec3<f32>, n: vec3<f32>, ndl: f32, z: f32, strength: f32) -> f32 {
    sun_paint = vec4<f32>(0.0);
    // (`count` 0: the frame has no map.)
    if sun_map.count == 0u || ndl <= 0.0 || z >= sun_map.look.w || strength <= 0.0 {
        return 1.0;
    }
    var k = 0u;
    loop {
        if k + 1u >= sun_map.count || z < sun_map.cascades[k].span.z {
            break;
        }
        k = k + 1u;
    }
    var blocked = sun_from(k, world, n, ndl);
    var tint = cascade_color(k);
    if k + 1u < sun_map.count {
        let mix_from = sun_map.cascades[k + 1u].span.w;
        if z > mix_from {
            let mixed = (z - mix_from) / (sun_map.cascades[k].span.z - mix_from);
            blocked = blocked + (sun_from(k + 1u, world, n, ndl) - blocked) * mixed;
            tint = mix(tint, cascade_color(k + 1u), mixed);
        }
    }
    sun_paint = vec4<f32>(tint, 1.0);
    let fade = clamp((sun_map.look.w - z) / (0.2 * sun_map.look.w), 0.0, 1.0);
    return 1.0 - strength * blocked * fade;
}

// `lin_finish`'s last step under the debug view: every lit pixel a little of
// its cascade's color, the shade more.
fn sun_shown(shown: vec3<f32>, visible: f32) -> vec3<f32> {
    if sun_map.paint != 0u && sun_paint.w > 0.0 {
        let tint = sun_paint.rgb * (1.0 - 0.6 * (1.0 - visible));
        return shown + (tint - shown) * (0.35 + 0.45 * (1.0 - visible));
    }
    return shown + (sun_map.debug.rgb - shown) * ((1.0 - visible) * sun_map.debug.w);
}
