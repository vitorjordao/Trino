// The linear tier's vertex stage on the GPU T&L path: `mesh_vertex`'s
// surface, its color before tint and light.

@vertex
fn vs_mesh_linear(v: MeshIn, inst: InstIn) -> LinOut {
    let m = mesh_vertex(v, inst);
    let flags = inst.misc.z;
    var out: LinOut;
    out.clip = m.out.clip;
    out.uv = vec3<f32>(m.out.uv, m.out.params.y);
    out.world = m.world;
    out.normal = m.normal;
    out.base = vec4<f32>(m.raw, m.out.color.a);
    out.tint = vec4<f32>(
        vec3<f32>(unpack(inst.misc.x).rgb) / 255.0,
        f32((flags >> 8u) & 255u) / 255.0,
    );
    // The set (3 bits), the light mask (8) and whether it receives (1).
    out.glow = vec4<f32>(vec3<f32>(unpack(inst.misc.y).rgb) / 255.0, f32((flags >> 16u) & 4095u));
    out.weights = m.out.weights;
    return out;
}
