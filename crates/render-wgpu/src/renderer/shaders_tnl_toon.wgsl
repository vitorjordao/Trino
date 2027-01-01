// Appended to shaders_tnl.wgsl + layers.wgsl + toon_ramp.wgsl (`toon.rs`).
// GPU T&L base-tier toon ramp pipelines: per-pixel two-band light with sun +
// local lamps summed before the ramp step, optional per-vertex `_RAMP` bias
// (buffer slot 2, `@location(15)`), emissive, gloss and fog.

struct GpuLight {
    pos_radius: vec4<f32>,
    color_spot: vec4<f32>,
    dir_cos: vec4<f32>,
    cone: vec4<f32>,
};

struct LightSet {
    sun_dir: vec4<f32>,
    sun_color: vec4<f32>,
    eye: vec4<f32>,
    lights: array<GpuLight, 8>,
};

struct LightSets {
    sets: array<LightSet, 29>,
};

@group(3) @binding(0) var<uniform> light_sets: LightSets;

struct MeshToonOut {
    @builtin(position) clip: vec4<f32>,
    // rgb: unfogged emissive * strength (0..1+); a: draw alpha.
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
    @location(3) normal: vec3<f32>,
    @location(4) base: vec4<f32>,
    // x: gloss 0..1, y: light set | mask << 5 | metal << 13, z: detail scale,
    // w: `cut_out`'s.
    @location(5) @interpolate(flat) params: vec4<f32>,
    // x: per-vertex ramp bias (0..1, 128/255 = neutral), y: fog factor (0..1),
    // z: 1 when multiply blend, w: unused.
    @location(6) weights: vec4<f32>,
};

@vertex
fn vs_mesh_toon(
    v: MeshIn,
    inst: InstIn,
    @location(15) toon_attr: vec4<u32>,
) -> MeshToonOut {
    let m = mesh_vertex(v, inst);
    let flags = inst.misc.z;
    let glow = unpack(inst.misc.y);
    let emissive = vec3<f32>(glow.rgb) * (f32(glow.a) / f32(STRENGTH_ONE)) / 255.0;
    var fog_f = 0.0;
    if ctx.fog_color.w > 0.5 {
        fog_f = clamp((m.view.z - ctx.fog_range.x) / (ctx.fog_range.y - ctx.fog_range.x), 0.0, 1.0);
    }
    var out: MeshToonOut;
    out.clip = m.out.clip;
    out.color = vec4<f32>(emissive, m.base.a);
    out.uv = m.out.uv;
    out.world = m.world;
    out.normal = select(vec3<f32>(0.0), m.normal, m.normal_len2 > 0.0);
    out.base = m.base;
    out.weights = vec4<f32>(
        f32(toon_attr.x) / 255.0,
        fog_f,
        select(0.0, 1.0, (inst.misc.w & FLAG_MULTIPLY) != 0u),
        1.0,
    );
    out.params = vec4<f32>(
        f32((flags >> 8u) & 255u) / 255.0,
        f32(((flags >> 16u) & 7u) | (((flags >> 28u) & 3u) << 3u)
            | (((flags >> 19u) & 255u) << 5u) | ((inst.palette.x >> 24u) << 13u)),
        m.out.params.y,
        m.out.params.z,
    );
    return out;
}

fn mesh_toon_color(in: MeshToonOut) -> vec4<f32> {
    let base = textureSample(t_sprite, s_sprite, in.uv);
    let detail = detail_factor(in.uv, in.params.z);
    let texel = vec4<f32>(base.rgb, base.a) * detail;
    let albedo = in.base.rgb * texel.rgb;
    var alpha = in.color.a * texel.a;
    var rgb = albedo + in.color.rgb * texel.rgb;
    if dot(in.normal, in.normal) >= 1e-8 {
        let packed = u32(in.params.y + 0.5);
        let lset = &light_sets.sets[packed & 31u];
        let mask = (packed >> 5u) & 255u;
        let metal = f32(packed >> 13u) / 255.0;
        let n = normalize(in.normal);
        let v = normalize((*lset).eye.xyz - in.world);
        let wet = (*lset).sun_color.w * smoothstep(0.55, 0.9, n.y);
        let gloss = max(in.params.x, wet * 0.9);
        let shine = vec3<f32>(1.0) + (albedo - vec3<f32>(1.0)) * metal;
        let ls = -normalize((*lset).sun_dir.xyz);
        let sun_on = select(0.0, 1.0, max((*lset).sun_color.r, max((*lset).sun_color.g, (*lset).sun_color.b)) > 0.0);
        var diff = max(dot(n, ls), 0.0) * sun_on;
        var spec = vec3<f32>(0.0);
        if gloss > 0.0 && dot(n, ls) > 0.0 {
            spec += (*lset).sun_color.rgb * specular(n, ls, v, gloss) * (1.0 - (*lset).sun_dir.w) * shine;
        }
        let count = u32((*lset).eye.w + 0.5);
        for (var i = 0u; i < count; i++) {
            if (mask & (1u << i)) == 0u {
                continue;
            }
            let li = &(*lset).lights[i];
            let pr = (*li).pos_radius;
            let to = pr.xyz - in.world;
            let d2 = dot(to, to);
            let r2 = pr.w * pr.w;
            if d2 >= r2 || d2 <= 0.0 {
                continue;
            }
            let k = 1.0 - d2 / r2;
            var att = k * k;
            let l = to * inverseSqrt(d2);
            let cs = (*li).color_spot;
            if cs.w > 0.5 {
                let dc = (*li).dir_cos;
                let t = clamp((dot(-l, dc.xyz) - dc.w) * (*li).cone.x, 0.0, 1.0);
                att *= t * t * (3.0 - 2.0 * t);
            }
            let ndl = max(dot(n, l), 0.0);
            let lamp_k = max(cs.r, max(cs.g, cs.b));
            diff += att * ndl * lamp_k;
            if gloss > 0.0 && ndl > 0.0 {
                spec += cs.rgb * att * specular(n, l, v, gloss) * shine;
            }
        }
        let band = toon_ramp_mix(diff, in.weights.x);
        let shade = layer_params.a[0].rgb;
        rgb = albedo * (1.0 - 0.4 * wet) * mix(shade, vec3<f32>(1.0), band)
            + in.color.rgb * texel.rgb + spec;
    }
    if layer_params.a[2].w > 0.5 {
        if in.weights.z > 0.5 {
            alpha *= 1.0 - in.weights.y;
        } else {
            rgb = mix(rgb, layer_params.a[2].rgb, in.weights.y);
        }
    }
    return vec4<f32>(rgb, alpha);
}

@fragment
fn fs_mesh_toon(in: MeshToonOut) -> @location(0) vec4<f32> {
    return mesh_toon_color(in);
}

@fragment
fn fs_mesh_toon_cut(in: MeshToonOut) -> @location(0) vec4<f32> {
    let c = mesh_toon_color(in);
    if cut_out(c.a, u32(in.params.w + 0.5), in.clip.xy) {
        discard;
    }
    return vec4<f32>(c.rgb, 1.0);
}

@fragment
fn fs_mesh_toon_mul(in: MeshToonOut) -> @location(0) vec4<f32> {
    return mul_mix(mesh_toon_color(in));
}
