
// ---------------------------------------------------------------------------
// Surface palettes (issue #367, ADR 0123): each vertex of a model says which
// of the palette's surfaces it is, and a triangle shades them together by
// height. `SurfacePalette::shade` (trino_core) is the CPU reference.
//
// Under a material's parallax (issue #366) the view ray is marched once over
// the heights of the triangle's surfaces, and everything is then read where
// it ends.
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
// The draw's parallax (`SurfUniform::of_palette`; all zero without one).
@group(1) @binding(14) var<uniform> surf_params: SurfParams;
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

// A triangle's flat number: its corners' surfaces, the draw's tint set (the
// instance's first color slot, its low bits) and, in bit 23, whether it is
// of the strip of `relief_edges` (`surfaces`' bit 14).
fn pal_flat(surfaces: u32, first_slot: u32) -> f32 {
    return f32((surfaces & 4095u) | ((first_slot & 31u) << 12u) | (((surfaces >> 14u) & 1u) << 23u));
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
        let turn = pal_turn();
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

// --- parallax -----------------------------------------------------------

// What the march reads heights from (`surface_common.wgsl`'s `surf_march`):
// the triangle's surfaces, of which the two that weigh most here are read
// along the ray and the third keeps what it has at the pixel.
struct SurfHeights {
    e: vec3<u32>,
    share: vec3<f32>,
    // Which of the three are read along the ray (bits).
    reads: u32,
    at: vec3<f32>,
    // The pixel's coordinate and its place on the nearest plane, over the
    // span: a projected surface reads by place.
    uv: vec2<f32>,
    planar: vec2<f32>,
    px: vec2<f32>,
    py: vec2<f32>,
    // The texture's directions in the world, and the normal that picks the
    // plane.
    t: vec3<f32>,
    b: vec3<f32>,
    per_m: vec2<f32>,
    n: vec3<f32>,
    mixed: f32,
};

// Where the coordinate `uv` lies on the nearest plane, over the span.
fn pal_planar_at(h: SurfHeights, uv: vec2<f32>) -> vec2<f32> {
    let d = (uv - h.uv) / h.per_m;
    return h.planar + pal_plane(h.t * d.x - h.b * d.y, h.n) * pal.head.x;
}

// The height of the surface `e` at `uv`, read as the surface is.
fn pal_height(h: SurfHeights, e: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> f32 {
    let entry = pal.entries[e];
    let packed = u32(entry.w + 0.5);
    let layer = packed & 31u;
    let flags = packed >> 5u;
    var at = uv;
    var gx = dx;
    var gy = dy;
    if (flags & 2u) != 0u {
        at = pal_planar_at(h, uv);
        gx = h.px;
        gy = h.py;
    }
    at *= entry.x;
    let size = textureDimensions(t_pal_maps);
    let lod = surf_lod(gx * entry.x, gy * entry.x, size);
    var z = textureSampleLevel(t_pal_maps, s_pal, at, layer, lod).w;
    if (flags & 1u) != 0u {
        let turn = pal_turn();
        let other = textureSampleLevel(t_pal_maps, s_pal, turn * at + vec2<f32>(0.5, 0.25), layer, lod).w;
        z = mix(z, other, h.mixed);
    }
    return z;
}

// The surface's height at `uv`, 0..1: the heights of the three, blended as
// the pixel's colors are.
fn surf_height_at(h: SurfHeights, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> f32 {
    var z = h.at;
    if (h.reads & 1u) != 0u {
        z.x = pal_height(h, h.e.x, uv, dx, dy);
    }
    if (h.reads & 2u) != 0u {
        z.y = pal_height(h, h.e.y, uv, dx, dy);
    }
    if (h.reads & 4u) != 0u {
        z.z = pal_height(h, h.e.z, uv, dx, dy);
    }
    let k = pal_blend(h.share, z);
    return dot(k, z);
}

fn pal_heights(e: vec3<u32>, share: vec3<f32>, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> SurfHeights {
    var h: SurfHeights;
    h.e = e;
    h.share = share;
    // The two heaviest that are there.
    var read = 0u;
    if share.x > 0.0 {
        read |= 1u;
    }
    if share.y > 0.0 {
        read |= 2u;
    }
    if share.z > 0.0 {
        read |= 4u;
    }
    if read == 7u {
        if share.x <= share.y && share.x <= share.z {
            read = 6u;
        } else if share.y <= share.z {
            read = 5u;
        } else {
            read = 3u;
        }
    }
    h.reads = read;
    return h;
}

// The third surface's height at the pixel (`surf_heights`' `at`).
fn pal_held(h: ptr<function, SurfHeights>, dx: vec2<f32>, dy: vec2<f32>) {
    let held = *h;
    if (held.reads & 1u) == 0u && held.share.x > 0.0 {
        (*h).at.x = pal_height(held, held.e.x, held.uv, dx, dy);
    }
    if (held.reads & 2u) == 0u && held.share.y > 0.0 {
        (*h).at.y = pal_height(held, held.e.y, held.uv, dx, dy);
    }
    if (held.reads & 4u) == 0u && held.share.z > 0.0 {
        (*h).at.z = pal_height(held, held.e.z, held.uv, dx, dy);
    }
}

// The turn of an untiled surface's second read.
fn pal_turn() -> mat2x2<f32> {
    let round = mat2x2<f32>(-0.6895405, 0.7242471, -0.7242471, -0.6895405);
    return round * UNTILE_SCALE;
}

// What each of three surfaces counts for, from their shares and heights.
fn pal_blend(share: vec3<f32>, z: vec3<f32>) -> vec3<f32> {
    let edge = clamp(share * 8.0, vec3<f32>(0.0), vec3<f32>(1.0));
    let score = (share + z * pal.head.y * edge) * step(vec3<f32>(1e-9), share);
    let floor_at = max(max(score.x, score.y), score.z) - pal.head.y;
    var k = max(score - floor_at, vec3<f32>(0.0)) * edge;
    let sum = k.x + k.y + k.z;
    if sum > 0.0 {
        k /= sum;
    }
    return k;
}

// The step per pixel of the coordinates of the surface that counts for most
// (xy along x, zw along y): what a view of the texel density reads.
var<private> pal_grid: vec4<f32>;

// Everything the palette says of a pixel, as `surf_pixel` says a surface's.
// `w`: the corners' first two barycentric weights, the dirt and the
// occlusion; `flat`: e0 | e1 << 4 | e2 << 8 | tint set << 12. `eye` and
// `to_sun` (toward the sun, any length) are for the parallax.
fn pal_pixel(uv: vec2<f32>, world: vec3<f32>, n: vec3<f32>, w: vec4<f32>, flat_number: u32, eye: vec3<f32>, to_sun: vec3<f32>) -> SurfPixel {
    let dpx = dpdx(world);
    let dpy = dpdy(world);
    let dx = dpdx(uv);
    let dy = dpdy(uv);
    let span = pal.head.x;
    var planar = mat3x2<f32>(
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

    // One march for all three: what follows reads where the ray ends.
    var p: SurfPixel;
    p.uv = uv;
    p.world = world;
    p.self_shadow = 1.0;
    var place = pal_plane(world, n);
    //#march
    if (u32(surf_params.head.w + 0.5) & SURF_PARALLAX) != 0u {
        let f = surf_frame(dpx, dpy, dx, dy, n);
        if f.ok && surf_fade(length(eye - world)) < 1.0 {
            var heights = pal_heights(vec3<u32>(e0, e1, e2), share, uv, dx, dy);
            heights.uv = uv;
            heights.planar = planar[0];
            heights.px = planar[1];
            heights.py = planar[2];
            heights.t = f.t;
            heights.b = f.b;
            heights.per_m = f.per_m;
            heights.n = f.n;
            heights.mixed = mixed;
            pal_held(&heights, dx, dy);
            // (Nothing on the strip of `relief_edges`: `pal_flat`.)
            let left = 1.0 - f32((flat_number >> 23u) & 1u);
            surf_parallax(&p, heights, dx, dy, f, eye, to_sun, left);
            planar[0] = pal_planar_at(heights, p.uv);
            let moved = (p.uv - uv) / f.per_m;
            place += pal_plane(f.t * moved.x - f.b * moved.y, n);
        }
    }
    //#end
    let at = mat3x2<f32>(p.uv, dx, dy);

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
            c = mat3x2<f32>(place, pal_plane(dpx, n), pal_plane(dpy, n));
        }
        let s = pal.head.z;
        let d = textureSampleGrad(t_pal_dirt, s_pal, c[0] * s, c[1] * s, c[2] * s);
        let a = clamp((w.z - (1.0 - d.a)) * 4.0, 0.0, 1.0);
        color *= mix(vec3<f32>(1.0), d.rgb, a);
    }

    p.base = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    p.surf = vec4<f32>(color, 0.0);
    p.occlusion = w.w;
    p.gloss = gloss;
    p.metal = -1.0;
    p.normal = n;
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
    pal_grid = vec4<f32>(cx, cy);
    let n2 = dot(n, n);
    if n2 > 1e-8 {
        let f = surf_frame(dpx, dpy, cx, cy, n);
        if f.ok {
            p.normal = n * inverseSqrt(n2) - surf_map_gradient(maps.xy, f, 1.0);
        }
    }
    surf_shine = vec2<f32>(p.gloss, p.metal);
    surf_sun = p.self_shadow;
    return p;
}
