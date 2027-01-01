// Appended to SCENE_WGSL + toon_ramp.wgsl (`toon.rs`).
// CPU T&L base-tier toon ramp fragment entry points: reuses `vs_tri_lit`
// (`LitOut`) with `in.color.rgb` = emissive * strength, `in.color.a` = alpha,
// `in.weights.x` = per-vertex `_RAMP` bias (0..1, 128/255 = neutral),
// `in.weights.y` = fog factor (0..1), `in.weights.z` = 1 for multiply.

fn tri_toon_color(in: LitOut) -> vec4<f32> {
    let base = textureSample(t_sprite, s_sprite, in.uv);
    let texel = vec4<f32>(base.rgb, base.a) * detail_texel(in.uv, in.tex);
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
fn fs_tri_toon(in: LitOut) -> @location(0) vec4<f32> {
    return tri_toon_color(in);
}

@fragment
fn fs_tri_toon_cut(in: LitOut) -> @location(0) vec4<f32> {
    let c = tri_toon_color(in);
    if cut_out(c.a, tri_cut(in.tex.x), in.clip.xy) {
        discard;
    }
    return vec4<f32>(c.rgb, 1.0);
}

@fragment
fn fs_tri_toon_mul(in: LitOut) -> @location(0) vec4<f32> {
    return mul_mix(tri_toon_color(in));
}
