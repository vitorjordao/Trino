// Linear-light tier toon ramp vertex stage on the GPU T&L path: identical to
// `linear_mesh.wgsl` plus `@location(15)` per-vertex `_RAMP` bias into
// `out.weights.x`.

@vertex
fn vs_mesh_linear_toon(
    v: MeshIn,
    inst: InstIn,
    @location(15) toon_attr: vec4<u32>,
) -> LinOut {
    let m = mesh_vertex(v, inst);
    let flags = inst.misc.z;
    var out: LinOut;
    out.clip = m.out.clip;
    out.uv = m.out.uv;
    out.world = m.world;
    out.normal = select(vec3<f32>(0.0), m.normal, m.normal_len2 > 0.0);
    out.base = vec4<f32>(m.raw, m.out.color.a);
    out.tint = vec4<f32>(
        vec3<f32>(unpack(inst.misc.x).rgb) / 255.0,
        lin_gloss_detail(
            f32((flags >> 8u) & 255u) / 255.0,
            m.out.params.y,
            mesh_cut(inst),
        ),
    );
    let bits = ((flags >> 16u) & 7u) | (((flags >> 28u) & 3u) << 3u)
        | (((flags >> 19u) & 255u) << 5u) | (((flags >> 27u) & 1u) << 13u);
    let metal = inst.palette.x >> 24u;
    let e = unpack(inst.misc.y);
    out.glow = vec4<f32>(
        lin_decode(vec3<f32>(e.rgb) / 255.0 * (f32(e.a) / f32(STRENGTH_ONE))),
        f32(bits | (metal << 14u)) + lin_cut_high(mesh_cut(inst)),
    );
    out.weights = vec4<f32>(f32(toon_attr.x) / 255.0, 0.0, 0.0, 1.0);
    return out;
}
