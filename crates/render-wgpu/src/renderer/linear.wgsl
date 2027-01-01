// The linear-light tier (issue #185, ADR 0067): the sun, the ambient, the
// local lights and the sun's shadow per pixel, in linear light, encoded
// once on the way out. The CPU reference is `trino_core::lit`.
//
// Appended to two modules (linear.rs): the GPU T&L's (shaders_tnl.wgsl +
// layers.wgsl, then linear_mesh.wgsl) and the scene's (SCENE_WGSL, then
// linear_tri.wgsl). Both already declare the draw's texture, detail layer
// and surface layers (group 1) and `specular`. LINEAR_GROUP is the light
// sets' slot in each: 3 and 2. SUNMAP is the map's texture type, set after
// the WebGL2 rewrite of the scene's depth.
//
// MIRRORS is `true` in the modules of a frame that mirrors its surroundings
// (ADR 0069) and `false` in the others', whose compiled code is then what it
// was without the reflection: even skipped at run time, the term made a
// driver round one pixel in 300,000 another way.
//
// MEASURED (ADR 0083) is the same switch for `Reflection::grazing` and
// `LinearLight::metal_shine`: `true` only in a frame that asks for one.

// TABLED (ADR 0089) again, for a sky mirrored by table.
//
// LAMPS is true in the modules of a frame whose lamps cast shadows (ADR
// 0084, `lamps_on` in linear.rs): the others' code is what it was.
const LAMPS: bool = false;
// TOON is true only in the stylized toon ramp pipelines (`toon.rs`, ADR 0115);
// false everywhere else so existing shaders compile identically.
const TOON: bool = false;

struct LinLight {
    pos_radius: vec4<f32>,
    // Linear color x intensity; w: 1 = a spot.
    color_spot: vec4<f32>,
    dir_cos: vec4<f32>,
    // x: 1 / (cos inner - cos outer); y: its map + 1 (0: no shadow); z: 1 =
    // the cone fades by the ramp squared (0: an S). The first light's w: the
    // set's sky table + 1 (0: none), then sh[0].w is the whole strength.
    cone: vec4<f32>,
};

struct LinSet {
    // xyz: toward the sun; w: the shadow's strength.
    to_sun: vec4<f32>,
    // rgb: linear, may pass 1; w: wetness.
    sun: vec4<f32>,
    // xyz: the camera; w: local light count.
    eye: vec4<f32>,
    // The view matrix's third row: view depth of a world point.
    depth: vec4<f32>,
    // rgb: linear; w: 1 when fog is on.
    fog: vec4<f32>,
    // x: fog near, y: 1 / (far - near), z: the diffuse share,
    // w: 1 = inverse-square local lights.
    misc: vec4<f32>,
    // The ambient's harmonics (`AmbientSh`), then what the normal's height
    // adds up and down (`Ambient::terms`). In w, the surroundings the
    // surfaces mirror (`Reflection`, times its strength): the horizon's rgb
    // in 0..2, what the sky adds to it in 3..5 and the ground in 6..8; up.w:
    // the strength, at most 1 (0: off).
    sh: array<vec4<f32>, 9>,
    up: vec4<f32>,
    // w: `grazing` and `metal_shine` (linear.rs, `measured`).
    down: vec4<f32>,
    lights: array<LinLight, 8>,
};

// One block (linear.rs, `SETS_PER_BLOCK`): 15,680 of the 16,384 bytes a
// WebGL2 uniform may have. The draw binds its block at a dynamic offset.
struct LinSets {
    sets: array<LinSet, 20>,
};

// The sun's map (`ShadowLookup`).
struct SunMap {
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
    // Offset along the normal (world), depth bias, spacing (uv), distance.
    look: vec4<f32>,
    // x: compares per side, y: 1 while the frame has a map, z:
    // `ShadowLookup::across`, w: a texel (uv).
    taps: vec4<f32>,
    // The debug view's shadow color, encoded; w: its opacity (0: no view).
    debug: vec4<f32>,
};

@group(LINEAR_GROUP) @binding(0) var<uniform> lin_sets: LinSets;
@group(LINEAR_GROUP) @binding(1) var<uniform> sun_map: SunMap;
@group(LINEAR_GROUP) @binding(2) var t_sun_map: SUNMAP;
@group(LINEAR_GROUP) @binding(3) var s_sun_map: sampler_comparison;

// The marked lamps' maps (`LampMap`).
struct LampMap {
    // xyz: the lamp; w: nearer than this nothing casts.
    pos: vec4<f32>,
    // far / (far - near), a face's half width at 1, strength, bias.
    look: vec4<f32>,
    // Texels per side (0: no such lamp), between two compares (texels),
    // compares per side, the lamp's reach.
    grid: vec4<f32>,
    // A spot's axis; w: 1 = six faces, along the world's axes.
    axis: vec4<f32>,
};
struct LampMaps { lamps: array<LampMap, 2> };
@group(LINEAR_GROUP) @binding(4) var<uniform> lamp_maps: LampMaps;
@group(LINEAR_GROUP) @binding(5) var t_lamp_maps: texture_depth_2d_array;
// The frame's sky tables, one under the other (sky.rs).
@group(LINEAR_GROUP) @binding(6) var t_skies: texture_2d<f32>;
@group(LINEAR_GROUP) @binding(7) var s_skies: sampler;

struct LinOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world: vec3<f32>,
    @location(2) normal: vec3<f32>,
    // The vertex color after the palette, encoded; w: the draw's alpha.
    @location(3) base: vec4<f32>,
    // rgb: the tint, encoded; w: `lin_gloss_detail`.
    @location(4) @interpolate(flat) tint: vec4<f32>,
    // rgb: the emissive times its strength, then decoded (may pass 1); w: the set |
    // light mask << 5 | receives << 13 | metal << 14 | `lin_cut_high` (exact in
    // f32 up to 24 bits).
    @location(5) @interpolate(flat) glow: vec4<f32>,
    // What the vertex weighs the draw's surface layers with.
    @location(6) weights: vec4<f32>,
};

const LIN_RECEIVES: u32 = 8192u;

// The gloss (0..1, a byte), the detail layer's scale (0..=16, 0 = none) and
// what the draw leaves out (`cut_out`'s first eleven bits) in one number: what
// crosses to the fragment fills six vectors, and a seventh cost a scene of
// small triangles a seventh more.
fn lin_gloss_detail(gloss: f32, detail: f32, cut: u32) -> f32 {
    return floor(gloss * 255.0 + 0.5) + detail * 256.0 + f32(cut & 2047u) * 8192.0;
}

// Its last two bits, over the metal in `glow`.
fn lin_cut_high(cut: u32) -> f32 {
    return f32((cut >> 11u) & 3u) * 4194304.0;
}

// The bits of a number above. (Past 2^23 a half added would round to the
// number beside it.)
fn lin_bits(v: f32) -> u32 {
    return u32(v + select(0.5, 0.0, v >= 8388608.0));
}

fn lin_decode(v: vec3<f32>) -> vec3<f32> {
    let c = max(v, vec3<f32>(0.0));
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn lin_encode(l: vec3<f32>) -> vec3<f32> {
    let c = max(l, vec3<f32>(0.0));
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

// `Ambient::eval` over its terms.
fn lin_ambient(s: u32, n: vec3<f32>) -> vec3<f32> {
    let l = &lin_sets.sets[s];
    var a = (*l).sh[0].rgb + (*l).sh[1].rgb * n.x + (*l).sh[2].rgb * n.y + (*l).sh[3].rgb * n.z;
    a += (*l).sh[4].rgb * (n.x * n.y) + (*l).sh[5].rgb * (n.y * n.z) + (*l).sh[6].rgb * (n.z * n.x);
    a += (*l).sh[7].rgb * ((3.0 * n.y * n.y - 1.0) * 0.5);
    a += (*l).sh[8].rgb * ((n.x * n.x - n.z * n.z) * 0.5);
    a = max(a, vec3<f32>(0.0));
    a += (*l).up.rgb * max(n.y, 0.0) + (*l).down.rgb * max(-n.y, 0.0);
    return max(a, vec3<f32>(0.0));
}

// `Reflection::grazing` and `LinearLight::metal_shine`, 12 bits each.
fn lin_measured(s: u32) -> vec2<f32> {
    // Exact as it is: both at 1 fill an f32's 24 bits, and + 0.5 would carry.
    let bits = u32(lin_sets.sets[s].down.w);
    return vec2<f32>(f32(bits & 4095u), f32(bits >> 12u)) / 4095.0;
}

// `SkyTable::at`: table `k` for roughness `r` around height `y`. The texel
// centers keep the filter inside the table's own rows.
fn lin_sky(k: f32, y: f32, r: f32) -> vec3<f32> {
    let h = clamp(y, -1.0, 1.0);
    let t = sign(h) * pow(abs(h), 1.0 / 3.0);
    let at = vec2<f32>((t * 0.5 + 0.5) * 31.0 + 0.5, k * 16.0 + pow(r, 2.0 / 3.0) * 15.0 + 0.5);
    return textureSampleLevel(t_skies, s_skies, at / vec2<f32>(32.0, 128.0), 0.0).rgb;
}

// `Reflection::mirrored_by`: the surroundings a surface of roughness `r` (1 −
// gloss) mirrors, `f0` of them head-on. The formulas are `Lobe`'s and
// `grazing_share`'s.
fn lin_mirror(s: u32, n: vec3<f32>, v: vec3<f32>, r: f32, f0: vec3<f32>, metal: f32) -> vec3<f32> {
    let l = &lin_sets.sets[s];
    let nv = clamp(dot(n, v), 0.0, 1.0);
    let a = r * r;
    // How much is gathered from everywhere: f0 * scale + bias.
    let bias = exp2(nv * (-5.849 - 9.317 * nv) + r * (-2.028 + 10.336 * nv - 7.155 * r));
    let whole = 1.0 - a * (1.433 - 2.362 * nv - 2.068 * r + 6.279 * r * nv - 0.245 * nv * nv
        + a * (1.013 - 3.366 * nv));
    // The height of the lobe's mean direction, and its blur of the horizon.
    let along_n = a * ((2.636 - 2.601 * nv) * (1.0 - r) + 0.629 * r);
    let along_m = (1.0 - a) * (1.0 + a * (0.548 * nv - 0.602));
    let y = along_n * n.y + along_m * (2.0 * nv * n.y - v.y);
    let width = r * (0.613 - 0.157 * r);
    let wide = sqrt(y * y * (1.0 - 0.497 * a) + width * width);
    var light = vec3<f32>((*l).sh[0].w, (*l).sh[1].w, (*l).sh[2].w)
        + vec3<f32>((*l).sh[3].w, (*l).sh[4].w, (*l).sh[5].w) * ((wide + y) * 0.5)
        + vec3<f32>((*l).sh[6].w, (*l).sh[7].w, (*l).sh[8].w) * ((wide - y) * 0.5);
    if TABLED && (*l).lights[0].cone.w > 0.5 {
        let mean = y / sqrt(along_n * along_n + along_m * along_m + 2.0 * along_n * along_m * nv);
        let eye = 2.0 * nv * n.y - v.y;
        let at = mix(mean, eye, lin_measured(s).x);
        light = min(lin_sky((*l).lights[0].cone.w - 1.0, at, r) * (*l).sh[0].w, vec3<f32>(32768.0));
    }
    var share = f0 * (whole - bias) + bias;
    if MEASURED {
        let edge = min(2.0 - r - 0.96 * (1.0 - metal), 1.0);
        let x = (1.0 - nv) * (1.0 - nv);
        let law = (f0 + (edge - f0) * (x * x)) / (1.0 + a * a);
        share += (law - share) * lin_measured(s).x;
    }
    return max(light * share, vec3<f32>(0.0));
}

// `trino_core::lit::metal_highlight`: GGX, `D · V · (n·l)`.
fn metal_highlight(n: vec3<f32>, l: vec3<f32>, v: vec3<f32>, gloss: f32) -> f32 {
    let nl = max(dot(n, l), 0.0);
    let nv = max(dot(n, v), 0.0);
    // 1 - (n.h)^2, precise where a sharp lobe reads it: near 0.
    let across = cross(n, normalize(l + v));
    let far = min(dot(across, across), 1.0);
    let r = max(1.0 - gloss, 0.05);
    let a2 = (r * r) * (r * r);
    let d = far + (1.0 - far) * a2;
    let mask = sqrt(vec2<f32>(nl, nv) * vec2<f32>(nl, nv) * (1.0 - a2) + a2);
    let vis = 0.5 * nl / max(nv * mask.x + nl * mask.y, 1e-9);
    return min(a2 / (d * d) * vis, 1024.0);
}

// `ShadowLookup::visibility`: how much of the sun reaches the point.
fn sun_visible(world: vec3<f32>, n: vec3<f32>, ndl: f32, z: f32, strength: f32) -> f32 {
    if sun_map.taps.y < 0.5 || ndl <= 0.0 || z >= sun_map.look.w || strength <= 0.0 {
        return 1.0;
    }
    let q = vec4<f32>(world + n * (sun_map.look.x * (2.0 - ndl)), 1.0);
    let m = vec3<f32>(dot(sun_map.row0, q), dot(sun_map.row1, q), dot(sun_map.row2, q));
    let edge = max(abs(m.x), abs(m.y));
    if edge >= 1.0 || m.z >= 1.0 {
        return 1.0;
    }
    let uv = vec2<f32>(m.x * 0.5 + 0.5, 0.5 - m.y * 0.5);
    let side = u32(sun_map.taps.x + 0.5);
    let k = (f32(side) - 1.0) * 0.5;
    // `ShadowLookup::rise`: as deep as the compares reach along the slope.
    let slope = abs(vec2<f32>(dot(sun_map.row0.xyz, n), dot(sun_map.row1.xyz, n)));
    let reach = k * sun_map.look.z + sun_map.taps.w;
    let gain = reach * (slope.x + slope.y) - 1.5 * sun_map.taps.w * max(slope.x, slope.y);
    let reference = m.z - sun_map.look.y - sun_map.taps.z * gain / max(ndl, 0.01);
    var lit = 0.0;
    for (var j = 0u; j < side; j = j + 1u) {
        for (var i = 0u; i < side; i = i + 1u) {
            let o = (vec2<f32>(f32(i), f32(j)) - vec2<f32>(k, k)) * sun_map.look.z;
            lit = lit + textureSampleCompareLevel(t_sun_map, s_sun_map, uv + o, reference);
        }
    }
    let blocked = 1.0 - lit / f32(side * side);
    let fade = clamp((sun_map.look.w - z) / (0.2 * sun_map.look.w), 0.0, 1.0)
        * (1.0 - smoothstep(0.9, 1.0, edge));
    return 1.0 - strength * blocked * fade;
}

// `LampMap::visibility`: how much of the marked lamp `k` reaches the point.
// Called at the top of the shading, never in the loop over the lights: what
// is alive around a loop of compares is kept in registers through all of it
// (ADR 0084, Measured).
fn lamp_visible(k: u32, world: vec3<f32>, n: vec3<f32>) -> f32 {
    let m = &lamp_maps.lamps[k];
    let near = (*m).pos.w;
    let d0 = world - (*m).pos.xyz;
    let far = (*m).grid.w;
    if dot(d0, d0) >= far * far || dot(n, d0) >= 0.0 {
        return 1.0;
    }
    var forward = (*m).axis.xyz;
    var layer = k * 6u;
    if (*m).axis.w > 0.5 {
        let a = abs(d0);
        if a.x >= a.y && a.x >= a.z {
            forward = vec3<f32>(select(1.0, -1.0, d0.x < 0.0), 0.0, 0.0);
            layer += select(0u, 1u, d0.x < 0.0);
        } else if a.y >= a.z {
            forward = vec3<f32>(0.0, select(1.0, -1.0, d0.y < 0.0), 0.0);
            layer += select(2u, 3u, d0.y < 0.0);
        } else {
            forward = vec3<f32>(0.0, 0.0, select(1.0, -1.0, d0.z < 0.0));
            layer += select(4u, 5u, d0.z < 0.0);
        }
    }
    let z0 = dot(d0, forward);
    if z0 <= near {
        return 1.0;
    }
    let side = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(forward.y) < 0.9);
    let right = normalize(cross(side, forward));
    let up = cross(forward, right);
    let size = (*m).grid.x;
    let spacing = (*m).grid.y;
    let texel = 2.0 * (*m).look.y * z0 / size;
    let taps = u32((*m).grid.z + 0.5);
    let k0 = (f32(taps) - 1.0) * 0.5;
    let facing = dot(n, forward);
    let slope = sqrt(max(1.0 - facing * facing, 0.0));
    let d = d0 + n * (texel * (k0 * spacing + 1.0) * 1.42 * slope);
    let z = max(dot(d, forward), near);
    let reference = (1.0 - near / max(z - texel - (*m).look.w, near)) * (*m).look.x;
    let uv = vec2<f32>(0.5, 0.5) + vec2<f32>(dot(d, right), -dot(d, up)) * (0.5 / (z * (*m).look.y));
    let out = abs(uv - vec2<f32>(0.5, 0.5));
    if max(out.x, out.y) >= 0.5 {
        return 1.0;
    }
    var lit = 0.0;
    for (var j = 0u; j < taps; j = j + 1u) {
        for (var i = 0u; i < taps; i = i + 1u) {
            let o = (vec2<f32>(f32(i), f32(j)) - vec2<f32>(k0, k0)) * (spacing / size);
            lit = lit + textureSampleCompareLevel(t_lamp_maps, s_sun_map, uv + o, i32(layer), reference);
        }
    }
    return 1.0 - (*m).look.z * (1.0 - lit / f32(taps * taps));
}

// What a surface gives back of a light from `dir`, per unit of its color.
// `diffuse`: the share its albedo scatters; `own`: of the highlights, the
// metal's.
fn lin_given(albedo: vec3<f32>, metal: f32, own: f32, gloss: f32, diffuse: f32, n: vec3<f32>, dir: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    var back = albedo * diffuse;
    if gloss > 0.0 {
        back += (1.0 + (albedo - 1.0) * metal) * (specular(n, dir, v, gloss) * (1.0 - own));
    }
    if MEASURED && own > 0.0 {
        back += (vec3<f32>(0.04) + (albedo - 0.04) * metal) * (metal_highlight(n, dir, v, gloss) * own);
    }
    return back;
}

// Linear light as the target takes it: fogged at view depth `z` (to white
// when it multiplies the frame, ADR 0085), encoded, and under the shadow's
// debug view its color where the sun doesn't reach.
fn lin_finish(s: u32, lit: vec3<f32>, z: f32, visible: f32, multiplies: bool) -> vec3<f32> {
    let l = &lin_sets.sets[s];
    var rgb = lit;
    if (*l).fog.w > 0.5 {
        let f = clamp((z - (*l).misc.x) * (*l).misc.y, 0.0, 1.0);
        rgb += (select((*l).fog.rgb, vec3<f32>(1.0), multiplies) - rgb) * f;
    }
    let shown = lin_encode(rgb);
    return shown + (sun_map.debug.rgb - shown) * ((1.0 - visible) * sun_map.debug.w);
}

fn linear_color(in: LinOut, multiplies: bool) -> vec4<f32> {
    // How much of each marked lamp reaches the point, before anything else is
    // alive, in one register.
    var lamps_seen = 0xffffffffu;
    if LAMPS {
        if (lin_bits(in.glow.w) & LIN_RECEIVES) != 0u && dot(in.normal, in.normal) >= 1e-8 {
            let g = normalize(in.normal);
            var seen = vec2<f32>(lamp_visible(0u, in.world, g), 1.0);
            if lamp_maps.lamps[1].grid.x > 0.0 {
                seen.y = lamp_visible(1u, in.world, g);
            }
            lamps_seen = pack2x16unorm(seen);
        }
    }
    // Sampled unconditionally: textureSample requires uniform control flow.
    let packed = lin_bits(in.tint.w);
    let detail_scale = f32((packed >> 8u) & 31u);
    let base = textureSample(t_sprite, s_sprite, in.uv);
    let detail = textureSample(t_detail, s_detail, in.uv * max(detail_scale, 1.0));
    let surf = layered(in.uv, base, in.weights, in.world);
    let relief = layer_relief(in.normal, in.world, surf.w);

    let bits = lin_bits(in.glow.w);
    let s = bits & 31u;
    let mask = (bits >> 5u) & 255u;
    let l = &lin_sets.sets[s];
    var texel = lin_decode(surf.rgb);
    if detail_scale > 0.0 {
        texel *= lin_decode(detail.rgb);
    }
    let albedo = lin_decode(in.base.rgb) * lin_decode(in.tint.rgb) * texel;
    let emissive = in.glow.rgb * texel;
    // `trino_core::surface`: a metal gives the lights' diffuse up, never the
    // ambient's, and colors its highlights.
    let metal = f32((bits >> 14u) & 255u) / 255.0;
    let z = dot((*l).depth, vec4<f32>(in.world, 1.0));
    let alpha = in.base.a * base.a * liquid_whole;
    if dot(in.normal, in.normal) < 1e-8 {
        // A mesh without a normal here: the ambient's average alone
        // (`Ambient::mean`).
        let mean = max((*l).sh[0].rgb + ((*l).up.rgb + (*l).down.rgb) * 0.25, vec3<f32>(0.0));
        return vec4<f32>(lin_finish(s, albedo * mean * (*l).misc.z + emissive, z, 1.0, multiplies), alpha);
    }
    let n = normalize(relief);
    let v = normalize((*l).eye.xyz - in.world);
    let wet = (*l).sun.w * smoothstep(0.55, 0.9, n.y);
    let gloss = liquid_gloss(max(f32(packed & 255u) / 255.0, wet * 0.9));
    // The normal the highlights and the mirror see.
    let nh = liquid_normal(n);

    let to_sun = (*l).to_sun.xyz;
    let ndl = max(dot(n, to_sun), 0.0);
    var visible = 1.0;
    if (bits & LIN_RECEIVES) != 0u {
        // The surface's own normal: the relief is no geometry to push off.
        let g = normalize(in.normal);
        // The debug view shows the shadow whole.
        let strength = select((*l).to_sun.w, 1.0, sun_map.debug.w > 0.0);
        visible = sun_visible(in.world, g, dot(g, to_sun), z, strength);
    }
    let sun = (*l).sun.rgb * visible;
    if TOON {
        // Sun diffuse with sun shadow + local lamps (with lamp shadows),
        // summed first so there is ONE ramp edge across both.
        let sun_on = select(0.0, 1.0, max((*l).sun.r, max((*l).sun.g, (*l).sun.b)) > 0.0);
        var diff = ndl * visible * sun_on;
        var spec = vec3<f32>(0.0);
        let shine = vec3<f32>(1.0) + (albedo - vec3<f32>(1.0)) * metal;
        if gloss > 0.0 && ndl > 0.0 {
            spec += sun * shine * specular(nh, to_sun, v, gloss);
        }
        let count = u32((*l).eye.w + 0.5);
        for (var i = 0u; i < count; i++) {
            if (mask & (1u << i)) == 0u {
                continue;
            }
            let li = &(*l).lights[i];
            let pr = (*li).pos_radius;
            let to = pr.xyz - in.world;
            let d2 = dot(to, to);
            let r2 = pr.w * pr.w;
            if d2 >= r2 || d2 <= 0.0 {
                continue;
            }
            let q = d2 / r2;
            let square = (*l).misc.w > 0.5;
            var att = (1.0 - q) * (1.0 - q);
            if square {
                let w = 1.0 - q * q;
                att = w * w / max(d2, 1e-4);
            }
            let dir = to * inverseSqrt(d2);
            let cs = (*li).color_spot;
            if cs.w > 0.5 {
                let dc = (*li).dir_cos;
                let t = clamp((dot(-dir, dc.xyz) - dc.w) * (*li).cone.x, 0.0, 1.0);
                att *= t * t * select(3.0 - 2.0 * t, 1.0, (*li).cone.z > 0.5);
            }
            let nl = max(dot(n, dir), 0.0);
            if LAMPS && (*li).cone.y > 0.5 {
                let seen = unpack2x16unorm(lamps_seen);
                att *= select(seen.y, seen.x, (*li).cone.y < 1.5);
            }
            let lamp_k = max(cs.r, max(cs.g, cs.b));
            diff += att * nl * lamp_k;
            if gloss > 0.0 && nl > 0.0 {
                spec += cs.rgb * att * shine * specular(nh, dir, v, gloss);
            }
        }
        var at = layer_params.b[0].x;
        if layer_params.b[0].z > 0.5 {
            at -= (in.weights.x * 255.0 - 128.0) / 128.0;
        }
        let soft = max(layer_params.b[0].y, 0.0);
        var band = 0.0;
        if soft <= 0.0 {
            band = select(0.0, 1.0, diff >= at);
        } else {
            band = smoothstep(at - soft, at + soft, diff);
        }
        let shade = layer_params.a[1].rgb;
        let rgb = emissive + albedo * (1.0 - 0.4 * wet) * mix(shade, vec3<f32>(1.0), band) + spec;
        return vec4<f32>(lin_finish(s, rgb, z, visible, multiplies), alpha);
    }
    let keep = 1.0 - metal;
    let given = (*l).misc.z * (1.0 - 0.4 * wet);
    // The share of the highlights that is the metal's own.
    var own = 0.0;
    if MEASURED {
        own = metal * lin_measured(s).y;
    }
    // One sum, every light straight into it: a sum each for the diffuse and
    // the highlights is registers the loop has to keep.
    var rgb = emissive + albedo * lin_ambient(s, n) * given;
    if ndl > 0.0 {
        rgb += sun * lin_given(albedo, metal, own, gloss, ndl * keep * given, nh, to_sun, v);
    }
    let count = u32((*l).eye.w + 0.5);
    for (var i = 0u; i < count; i++) {
        if (mask & (1u << i)) == 0u {
            continue;
        }
        let li = &(*l).lights[i];
        let pr = (*li).pos_radius;
        let to = pr.xyz - in.world;
        let d2 = dot(to, to);
        let r2 = pr.w * pr.w;
        if d2 >= r2 || d2 <= 0.0 {
            continue;
        }
        let q = d2 / r2;
        let square = (*l).misc.w > 0.5;
        var att = (1.0 - q) * (1.0 - q);
        if square {
            let w = 1.0 - q * q;
            att = w * w / max(d2, 1e-4);
        }
        let dir = to * inverseSqrt(d2);
        let cs = (*li).color_spot;
        if cs.w > 0.5 {
            let dc = (*li).dir_cos;
            let t = clamp((dot(-dir, dc.xyz) - dc.w) * (*li).cone.x, 0.0, 1.0);
            att *= t * t * select(3.0 - 2.0 * t, 1.0, (*li).cone.z > 0.5);
        }
        let nl = max(dot(n, dir), 0.0);
        if LAMPS && (*li).cone.y > 0.5 {
            let seen = unpack2x16unorm(lamps_seen);
            att *= select(seen.y, seen.x, (*li).cone.y < 1.5);
        }
        let c = cs.rgb * att;
        if nl > 0.0 {
            rgb += c * lin_given(albedo, metal, own, gloss, nl * keep * given, nh, dir, v);
        }
    }
    if MIRRORS && (*l).up.w > 0.0 {
        rgb += lin_mirror(s, nh, v, 1.0 - gloss, vec3<f32>(0.04) + (albedo - 0.04) * metal, metal);
        // A metal's share of the ambient stood in for it.
        rgb -= albedo * lin_ambient(s, n) * (metal * (*l).up.w * given);
    }
    return vec4<f32>(lin_finish(s, rgb, z, visible, multiplies), alpha);
}

@fragment
fn fs_linear(in: LinOut) -> @location(0) vec4<f32> {
    return linear_color(in, false);
}

@fragment
fn fs_linear_mul(in: LinOut) -> @location(0) vec4<f32> {
    return mul_mix(linear_color(in, true));
}

// A texture whose alpha is a mask (`fs_mesh_cut`).
@fragment
fn fs_linear_cut(in: LinOut) -> @location(0) vec4<f32> {
    let c = linear_color(in, false);
    let cut = (lin_bits(in.tint.w) >> 13u) | ((lin_bits(in.glow.w) >> 22u) << 11u);
    if cut_out(c.a, cut, in.clip.xy) {
        discard;
    }
    return vec4<f32>(c.rgb, 1.0);
}
