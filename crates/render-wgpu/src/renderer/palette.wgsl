
// ---------------------------------------------------------------------------
// Surface palettes (issue #367, ADR 0123): each vertex of a model says which
// of the palette's surfaces it is, and a triangle shades them together by
// height. `SurfacePalette::shade` (trino_core) is the CPU reference.
//
// Appended (palette.rs) to copies of the modules that light per pixel, after
// `surface_common.wgsl`, as the maps of `surface.wgsl` are.

struct PalParams {
    // x: uv_scale, y: gloss, z: the tint slot (0: none), w: the layer of the
    // arrays + 32 * (untile + 2 * project).
    entries: array<vec4<f32>, 16>,
    // x: 1 / span_m, y: blend, z: dirt_scale, w: 1 with a dirt texture, 3 with
    // one read on the nearest plane.
    head: vec4<f32>,
    // x: 1 / the variation's scale, y: brightness, z: hue.
    vary: vec4<f32>,
    // 32 sets of the four color slots (set 0: the palette's own).
    tints: array<vec4<f32>, 128>,
};

@group(1) @binding(10) var t_pal_color: texture_2d_array<f32>;
@group(1) @binding(11) var t_pal_maps: texture_2d_array<f32>;
@group(1) @binding(12) var t_pal_dirt: texture_2d<f32>;
@group(1) @binding(13) var<uniform> pal: PalParams;
@group(1) @binding(15) var s_pal: sampler;

// The core's `sin_turns`.
fn pal_sin_turns(t: f32) -> f32 {
    let s = t + 0.5;
    let u = 2.0 * (s - floor(s)) - 1.0;
    let y = 4.0 * u * (1.0 - abs(u));
    return 0.225 * (y * abs(y) - y) + y;
}

// `nearest_plane` of a place, or of how it changes: `n` chooses the plane.
fn pal_plane(v: vec3<f32>, n: vec3<f32>) -> vec2<f32> {
    let a = abs(n);
    if a.y >= a.x && a.y >= a.z {
        return v.xz;
    }
    if a.x >= a.z {
        return vec2<f32>(v.z, -v.y);
    }
    return vec2<f32>(v.x, -v.y);
}

// The corners' stream of a mesh's draw (`SurfVertex`): x = e0 | e1 << 4 |
// e2 << 8 | corner << 12, y = dirt | occlusion << 8.
fn pal_weights(corner: vec2<u32>) -> vec4<f32> {
    let k = (corner.x >> 12u) & 3u;
    return vec4<f32>(
        f32(k == 0u),
        f32(k == 1u),
        f32(corner.y & 255u) / 255.0,
        f32((corner.y >> 8u) & 255u) / 255.0,
    );
}

// A triangle's flat number: its corners' surfaces and the draw's tint set
// (the instance's first color slot, its low bits).
fn pal_flat(surfaces: u32, first_slot: u32) -> f32 {
    return f32((surfaces & 4095u) | ((first_slot & 31u) << 12u));
}

// A draw's share of a change of level (`cut_out`'s bits 8..13) over the flat
// number: bits 17..22, which the linear tier's cut reads back.
fn pal_share(cut: u32) -> f32 {
    return f32((cut >> 8u) << 17u);
}

// A surface's two layers at a pixel, and what it scores in the blend.
struct PalTap {
    color: vec3<f32>,
    maps: vec4<f32>,
    // The tint's slot and the gloss.
    slot: f32,
    gloss: f32,
    score: f32,
    edge: f32,
    // Where it was read from, per pixel.
    uv: vec2<f32>,
    dx: vec2<f32>,
    dy: vec2<f32>,
};

// `e`: the surface, `share`: its barycentric weight (0: not counted).
// `at`: the coordinates with their changes; `planar`: those of the nearest
// plane over the span.
fn pal_tap(e: u32, share: f32, at: mat3x2<f32>, planar: mat3x2<f32>, mixed: f32) -> PalTap {
    var t: PalTap;
    if share <= 0.0 {
        return t;
    }
    let entry = pal.entries[e];
    let packed = u32(entry.w + 0.5);
    let layer = packed & 31u;
    let flags = packed >> 5u;
    var c = at;
    if (flags & 2u) != 0u {
        c = planar;
    }
    t.uv = c[0] * entry.x;
    t.dx = c[1] * entry.x;
    t.dy = c[2] * entry.x;
    var color = textureSampleGrad(t_pal_color, s_pal, t.uv, layer, t.dx, t.dy).rgb;
    var maps = textureSampleGrad(t_pal_maps, s_pal, t.uv, layer, t.dx, t.dy);
    if (flags & 1u) != 0u {
        let round = mat2x2<f32>(-0.6895405, 0.7242471, -0.7242471, -0.6895405);
        let turn = round * UNTILE_SCALE;
        let uv = turn * t.uv + vec2<f32>(0.5, 0.25);
        let dx = turn * t.dx;
        let dy = turn * t.dy;
        color = mix(color, textureSampleGrad(t_pal_color, s_pal, uv, layer, dx, dy).rgb, mixed);
        var other = textureSampleGrad(t_pal_maps, s_pal, uv, layer, dx, dy);
        // Its directions are the turned texture's: turn them back. (Up the
        // picture is against v, so the turn reads forward.)
        other = vec4<f32>((round * (other.xy * 255.0 - 128.0) + 128.0) / 255.0, other.zw);
        maps = mix(maps, other, mixed);
    }
    t.color = color;
    t.maps = maps;
    t.slot = entry.z;
    t.gloss = entry.y;
    t.edge = clamp(share * 8.0, 0.0, 1.0);
    t.score = share + maps.w * pal.head.y * t.edge;
    return t;
}

// The tint of a set's slot (white for a surface without one).
fn pal_tint(tint_set: u32, slot: f32) -> vec3<f32> {
    if slot < 0.5 {
        return vec3<f32>(1.0);
    }
    return pal.tints[tint_set * 4u + u32(slot + 0.5) - 1u].rgb;
}

// Rodrigues' rotation about (1, 1, 1) / sqrt(3) (`turn_hue`).
fn pal_turn_hue(c: vec3<f32>, turns: f32) -> vec3<f32> {
    let s = pal_sin_turns(turns);
    let k = pal_sin_turns(turns + 0.25);
    let along = (c.r + c.g + c.b) * (1.0 - k) / 3.0;
    // (A strong color turns past black.)
    return max(c * k + 0.57735026 * (c.brg - c.gbr) * s + vec3<f32>(along), vec3<f32>(0.0));
}

// Everything the palette says of a pixel, as `surf_pixel` says a surface's.
// `w`: the corners' first two barycentric weights, the dirt and the
// occlusion; `flat`: e0 | e1 << 4 | e2 << 8 | tint set << 12.
fn pal_pixel(uv: vec2<f32>, world: vec3<f32>, n: vec3<f32>, w: vec4<f32>, flat_number: u32) -> SurfPixel {
    let dpx = dpdx(world);
    let dpy = dpdy(world);
    let dx = dpdx(uv);
    let dy = dpdy(uv);
    let at = mat3x2<f32>(uv, dx, dy);
    let span = pal.head.x;
    let planar = mat3x2<f32>(
        pal_plane(world, n) * span,
        pal_plane(dpx, n) * span,
        pal_plane(dpy, n) * span,
    );
    let v = world.xz * pal.vary.x;
    let noise = vec2<f32>(
        pal_sin_turns(v.x + 0.17) * pal_sin_turns(v.y + 0.59),
        pal_sin_turns(0.437 * v.x - 0.9 * v.y + 0.11) * pal_sin_turns(0.9 * v.x + 0.437 * v.y + 0.43),
    );
    let mixed = smoothstep(0.35, 0.65, 0.5 + 0.5 * noise.y);

    let e0 = flat_number & 15u;
    let e1 = (flat_number >> 4u) & 15u;
    let e2 = (flat_number >> 8u) & 15u;
    let tint_set = (flat_number >> 12u) & 31u;
    let b = vec3<f32>(w.x, w.y, max(1.0 - w.x - w.y, 0.0));
    // Equal surfaces are one: their weights add.
    var share = b;
    if e1 == e0 {
        share.x += share.y;
        share.y = 0.0;
    }
    if e2 == e0 {
        share.x += share.z;
        share.z = 0.0;
    } else if e2 == e1 {
        share.y += share.z;
        share.z = 0.0;
    }
    let t0 = pal_tap(e0, share.x, at, planar, mixed);
    let t1 = pal_tap(e1, share.y, at, planar, mixed);
    let t2 = pal_tap(e2, share.z, at, planar, mixed);

    let floor_at = max(max(t0.score, t1.score), t2.score) - pal.head.y;
    var k = max(vec3<f32>(t0.score, t1.score, t2.score) - floor_at, vec3<f32>(0.0))
        * vec3<f32>(t0.edge, t1.edge, t2.edge);
    let sum = k.x + k.y + k.z;
    if sum > 0.0 {
        k /= sum;
    }

    var color = k.x * t0.color * pal_tint(tint_set, t0.slot) + k.y * t1.color * pal_tint(tint_set, t1.slot)
        + k.z * t2.color * pal_tint(tint_set, t2.slot);
    let maps = k.x * t0.maps + k.y * t1.maps + k.z * t2.maps;
    // (Each surface's gloss stops at a mirror's: past 1 the lobe is no lobe.)
    let shine = min((vec3<f32>(1.0) - vec3<f32>(t0.maps.z, t1.maps.z, t2.maps.z))
        * vec3<f32>(t0.gloss, t1.gloss, t2.gloss), vec3<f32>(1.0));
    let gloss = dot(k, shine);

    color = pal_turn_hue(color, pal.vary.z * 0.5 * (noise.x - noise.y))
        * (1.0 + pal.vary.y * 0.5 * (noise.x + noise.y));

    if pal.head.w > 0.5 {
        var c = at;
        if pal.head.w > 2.5 {
            c = mat3x2<f32>(pal_plane(world, n), pal_plane(dpx, n), pal_plane(dpy, n));
        }
        let s = pal.head.z;
        let d = textureSampleGrad(t_pal_dirt, s_pal, c[0] * s, c[1] * s, c[2] * s);
        let a = clamp((w.z - (1.0 - d.a)) * 4.0, 0.0, 1.0);
        color *= mix(vec3<f32>(1.0), d.rgb, a);
    }

    var p: SurfPixel;
    p.uv = uv;
    p.world = world;
    p.self_shadow = 1.0;
    p.base = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    p.surf = vec4<f32>(color, 0.0);
    p.occlusion = w.w;
    p.gloss = gloss;
    p.metal = -1.0;
    p.normal = n;
    let n2 = dot(n, n);
    if n2 > 1e-8 {
        // The directions of the surface that counts for most.
        var cx = t0.dx;
        var cy = t0.dy;
        if k.y > k.x && k.y >= k.z {
            cx = t1.dx;
            cy = t1.dy;
        } else if k.z > k.x && k.z > k.y {
            cx = t2.dx;
            cy = t2.dy;
        }
        let f = surf_frame(dpx, dpy, cx, cy, n);
        if f.ok {
            p.normal = n * inverseSqrt(n2) - surf_map_gradient(maps.xy, f, 1.0);
        }
    }
    surf_shine = vec2<f32>(p.gloss, p.metal);
    return p;
}
