// The views over the GPU T&L's meshes (debug_view.wgsl): the vertex stage of
// every other draw (`mesh_vertex`). `inst.misc` is a copy of the instance's
// with the draw's tag in the bits no view reads (`gpu_tnl.rs::view_misc`),
// so that a view takes no vertex attribute of its own.

// `ViewVary::tag` from where `view_misc` put it.
fn view_tag(inst: InstIn) -> vec2<u32> {
    let z = inst.misc.z;
    let painted = select(0u, 1u, (z & FLAG_PAINTED) != 0u);
    return vec2<u32>(
        ((z >> 8u) & 255u) | ((inst.palette.x >> 24u) << 8u) | (((z >> 19u) & 7u) << 16u)
            | (painted << 19u) | (((z >> 22u) & 1u) << 20u) | (((z >> 16u) & 7u) << 21u)
            | (((z >> 23u) & 1u) << 24u),
        inst.misc.y,
    );
}

@vertex
fn vs_view(v: MeshIn, inst: InstIn, @builtin(vertex_index) index: u32) -> ViewVary {
    let m = mesh_vertex(v, inst);
    let tag = view_tag(inst);
    var out: ViewVary;
    out.clip = m.out.clip;
    out.uv = m.out.uv;
    out.view_z = m.view.z;
    out.world = m.world;
    out.normal = m.normal;
    if (tag.x & 0x100000u) != 0u {
        // Water, lifted as `vs_mesh_water` lifts it.
        let si = (tag.x >> 21u) & 7u;
        let h = water_height(si, m.world.xz);
        let p = m.view + h * ctx.view_up.xyz;
        out.clip = vec4<f32>(p.x * ctx.proj.x, p.y * ctx.proj.y, p.z - ctx.proj.z, p.z);
        out.uv = v.uv + water_sets.sets[si].scroll.xy;
        out.view_z = p.z;
        out.world.y += h;
    }
    out.base = m.base;
    out.tint = vec3<f32>(1.0);
    if (tag.x & 0x1000000u) != 0u {
        out.base = vec4<f32>(m.raw, m.base.a);
        out.tint = vec3<f32>(unpack(inst.misc.x).rgb) / 255.0;
    }
    out.raw = vec4<f32>(v.color) / 255.0;
    out.tag = tag;
    out.tex = vec2<f32>(m.out.params.y, 0.0);
    out.corner = view_corner(index);
    out.eye = ctx.eye.xyz;
    return out;
}

fn view_texel(uv: vec2<f32>, mode: u32) -> vec4<f32> {
    return textureSample(t_sprite, s_sprite, uv);
}

fn view_detail(uv: vec2<f32>, scale: f32, mode: u32) -> vec4<f32> {
    return detail_factor(uv, scale);
}
