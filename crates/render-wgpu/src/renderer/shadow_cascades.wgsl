// The sun's map in cascades (ADR 0135): appended to shadow_map.wgsl, whose
// `MapParams` gets `count`, `paint` and `cascades` (cascades.rs). The maps
// are the tiles of one depth atlas. A pixel takes its cascade by view depth
// and mixes the next one in over the last part of it; the reference is
// `trino_core::shadow_cascades::CascadeLookup`.

struct Cascade {
    // World to this map: x, y -1..1, z 0..1 from the light.
    map0: vec4<f32>,
    map1: vec4<f32>,
    map2: vec4<f32>,
    // Offset along the normal (world), depth bias, tap spacing (tile uv),
    // `ShadowLookup::across`.
    look: vec4<f32>,
    // Filter radius gained per world unit of blocker distance (tile uv), the
    // map's depth range (world), the view depth it ends at and the one from
    // which the cascade before mixes it in.
    span: vec4<f32>,
    // Its tile of the atlas: origin and size, uv.
    tile: vec4<f32>,
};

// Texels per side of a tile.
fn tile_texels(tile: vec4<f32>) -> f32 {
    return f32(textureDimensions(t_shadow).x) * tile.z;
}

// Tile uv `t` in the atlas, kept half a texel inside the tile, as a map of
// its own clamps at its edge.
fn atlas_uv(tile: vec4<f32>, t: vec2<f32>, half: f32) -> vec2<f32> {
    return tile.xy + clamp(t, vec2<f32>(half), vec2<f32>(1.0 - half)) * tile.zw;
}

// `blockers` over one tile.
fn tile_blockers(
    tile: vec4<f32>,
    uv: vec2<f32>,
    reference: f32,
    slope: vec2<f32>,
    bias: f32,
    n: u32,
    step: f32,
) -> vec2<f32> {
    let size = tile_texels(tile);
    let texel = 1.0 / size;
    let origin = vec2<i32>(tile.xy * vec2<f32>(textureDimensions(t_shadow)) + vec2<f32>(0.5));
    let hi_t = vec2<i32>(i32(size + 0.5) - 1);
    let c = (f32(n) - 1.0) * 0.5;
    var sum = 0.0;
    var found = 0.0;
    for (var j = 0u; j < n; j = j + 1u) {
        for (var i = 0u; i < n; i = i + 1u) {
            let o = (vec2<f32>(f32(i), f32(j)) - vec2<f32>(c, c)) * step;
            let q = clamp(vec2<i32>((uv + o) * size), vec2<i32>(0, 0), hi_t);
            let d = map_depth(origin + q);
            let gain = max(bias * length(o) / texel, dot(slope, abs(o) + texel));
            if d < reference - gain {
                sum = sum + d;
                found = found + 1.0;
            }
        }
    }
    return vec2<f32>(sum, found);
}

// `pcf` over one tile.
fn tile_pcf(
    tile: vec4<f32>,
    uv: vec2<f32>,
    behind: f32,
    slope: vec2<f32>,
    side: u32,
    spacing: f32,
) -> f32 {
    let k = (f32(side) - 1.0) * 0.5;
    let texel = 1.0 / tile_texels(tile);
    let reference = behind - ((k * spacing + texel) * (slope.x + slope.y)
        - 1.5 * texel * max(slope.x, slope.y));
    var lit = 0.0;
    for (var j = 0u; j < side; j = j + 1u) {
        for (var i = 0u; i < side; i = i + 1u) {
            let o = (vec2<f32>(f32(i), f32(j)) - vec2<f32>(k, k)) * spacing;
            lit = lit + textureSampleCompareLevel(
                t_shadow, s_shadow, atlas_uv(tile, uv + o, 0.5 * texel), reference);
        }
    }
    return 1.0 - lit / f32(side * side);
}

// How much of the light cascade `k` finds blocked at `world` (the even
// filter, contact hardening and the height fade, as `fs_shadow_map`); the
// last map also fades out toward its edge. -1: outside its box.
fn cascade_blocked(k: u32, world: vec3<f32>, wn: vec3<f32>, ndl: f32) -> f32 {
    let s = &P.cascades[k];
    let q = vec4<f32>(world + wn * (*s).look.x * (2.0 - ndl), 1.0);
    let m = vec3<f32>(dot((*s).map0, q), dot((*s).map1, q), dot((*s).map2, q));
    let edge = max(abs(m.x), abs(m.y));
    if edge >= 1.0 || m.z >= 1.0 {
        return -1.0;
    }
    let tile = (*s).tile;
    let uv = vec2<f32>(m.x * 0.5 + 0.5, 0.5 - m.y * 0.5);
    let bias = (*s).look.y;
    let spacing = (*s).look.z;
    let reference = m.z - bias;
    let slope = abs(vec2<f32>(dot((*s).map0.xyz, wn), dot((*s).map1.xyz, wn)))
        * ((*s).look.w / max(ndl, 0.01));
    var blocked = tile_pcf(tile, uv, reference, slope, P.taps, spacing);
    var lift = 1.0;
    let growth = (*s).span.x;
    if growth > 0.0 || P.fade > 0.0 {
        let texel = 1.0 / tile_texels(tile);
        let wide = 3u * P.taps;
        let gap = max(spacing, 2.5 * texel);
        let base = (f32(P.taps) - 1.0) * 0.5 * spacing;
        let widest = max(base, (f32(wide) - 1.0) * 0.5 * gap);
        var found = tile_blockers(tile, uv, reference, slope, bias, 4u, widest * 2.0 / 3.0);
        if blocked > 0.0 {
            found = found + tile_blockers(tile, uv, reference, slope, bias, P.taps, spacing);
        }
        if found.y > 0.0 {
            let dist = max(m.z - found.x / found.y, 0.0) * (*s).span.y;
            if P.fade > 0.0 {
                lift = clamp(1.0 - dist / P.fade, 0.0, 1.0);
            }
            let grow = min(dist * growth, widest - base);
            if grow > 0.0 && lift > 0.0 {
                let r = base + grow;
                let side = clamp(u32(ceil(2.0 * r / gap - 0.001)) + 1u, P.taps, wide);
                blocked = tile_pcf(tile, uv, reference, slope, side, 2.0 * r / f32(side - 1u));
            }
        }
    }
    if k + 1u == P.count {
        blocked = blocked * (1.0 - smoothstep(0.9, 1.0, edge));
    }
    return blocked * lift;
}

// Cascade `k`'s answer, or that of the first after it whose box holds the
// point.
fn cascade_from(k: u32, world: vec3<f32>, wn: vec3<f32>, ndl: f32) -> f32 {
    for (var i = k; i < P.count; i = i + 1u) {
        let b = cascade_blocked(i, world, wn, ndl);
        // (Not `>= 0.0`: a lit point's `1 - lit / n` is a hair under it on a
        // GPU that divides by multiplying, and the coarser map showed.)
        if b > -0.5 {
            return b;
        }
    }
    return 0.0;
}

@fragment
fn fs_cascades(in: FullOut) -> @location(0) vec4<f32> {
    let p = vec2<i32>(in.clip.xy);
    let d = depth_at(p);
    if d >= 1.0 {
        discard;
    }
    let c = view_pos(p, d);
    if c.z >= P.distance {
        discard;
    }
    let l = pos_at(p - vec2<i32>(1, 0));
    let r = pos_at(p + vec2<i32>(1, 0));
    let u = pos_at(p - vec2<i32>(0, 1));
    let b = pos_at(p + vec2<i32>(0, 1));
    let dx = select(c - l, r - c, abs(r.z - c.z) < abs(c.z - l.z));
    let dy = select(c - u, b - c, abs(b.z - c.z) < abs(c.z - u.z));
    var n = normalize(cross(dx, dy));
    if dot(n, c) > 0.0 {
        n = -n;
    }
    let wn = normalize(dir_to_world(n));
    let ndl = dot(wn, P.to_light.xyz);
    if ndl <= 0.0 {
        discard;
    }
    let world = to_world(c);
    var k = 0u;
    loop {
        if k + 1u >= P.count || c.z < P.cascades[k].span.z {
            break;
        }
        k = k + 1u;
    }
    var blocked = cascade_from(k, world, wn, ndl);
    var mixed = 0.0;
    if k + 1u < P.count {
        let mix_from = P.cascades[k + 1u].span.w;
        if c.z > mix_from {
            mixed = (c.z - mix_from) / (P.cascades[k].span.z - mix_from);
            blocked = blocked + (cascade_from(k + 1u, world, wn, ndl) - blocked) * mixed;
        }
    }
    var fog = 0.0;
    if P.fog_far > P.fog_near {
        fog = clamp((c.z - P.fog_near) / (P.fog_far - P.fog_near), 0.0, 1.0);
    }
    let fade = clamp((P.distance - c.z) / (0.2 * P.distance), 0.0, 1.0)
        * (1.0 - fog)
        * smoothstep(0.0, 0.2, ndl);
    var color = P.color.rgb;
    var a = P.color.a * blocked * fade;
    if P.paint != 0u {
        // Every lit pixel a little of its cascade's color, the shade more.
        var tint = cascade_color(k);
        if mixed > 0.0 {
            tint = mix(tint, cascade_color(k + 1u), mixed);
        }
        color = tint * (1.0 - 0.6 * blocked);
        a = 0.35 + 0.45 * blocked * fade;
    }
    if a <= 0.0 {
        discard;
    }
    return vec4<f32>(color, a);
}
