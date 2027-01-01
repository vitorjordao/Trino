// The linear tier's vertex stage on the GPU T&L path: `mesh_vertex`'s
// surface, its color before tint and light.

@vertex
fn vs_mesh_linear(v: MeshIn, inst: InstIn) -> LinOut {
    let m = mesh_vertex(v, inst);
    let flags = inst.misc.z;
    var out: LinOut;
    out.clip = m.out.clip;
    out.uv = m.out.uv;
    out.world = m.world;
    // A mesh's zero normal stays zero (`normalize` made it anything).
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
    // `LitDraw::flags`: the set's low bits at 16 and its high ones at 28,
    // the light mask at 19, whether it receives at 27; as `glow` wants them.
    let bits = ((flags >> 16u) & 7u) | (((flags >> 28u) & 3u) << 3u)
        | (((flags >> 19u) & 255u) << 5u) | (((flags >> 27u) & 1u) << 13u);
    // The metal is the first palette color's spare byte.
    let metal = inst.palette.x >> 24u;
    let e = unpack(inst.misc.y);
    out.glow = vec4<f32>(
        // Strength first, then the decode (`trino_core::lit::emission`): the
        // light the base tier's emissive gives.
        lin_decode(vec3<f32>(e.rgb) / 255.0 * (f32(e.a) / f32(STRENGTH_ONE))),
        f32(bits | (metal << 14u)) + lin_cut_high(mesh_cut(inst)),
    );
    out.weights = m.weights;
    return out;
}
