
// ---------------------------------------------------------------------------
// A decal over a marched surface (issues #373 and #366, ADR 0129 §8).
// Appended after `surface.wgsl` in the modules of such draws alone
// (`Fill::Under`): the height bound as the map's is the surface's under the
// decal, and `weights.xy` is that surface's texture coordinate, which the
// vertex stage takes from where a still mesh keeps its joints (a decal has no
// layers to weigh).

const SURF_UNDER: u32 = 128u;

// March the ray over the surface under the decal, as that surface does, and
// move the decal's own coordinate by what the march moved the other: by the
// two coordinates' change from pixel to pixel (`d`: the decal's by x, then by
// y; `du`: the surface's). `at` comes as the surface's coordinate of the flat
// face and leaves as where its ray ended.
fn surf_under_march(p: ptr<function, SurfPixel>, at: ptr<function, vec2<f32>>, du: vec4<f32>, d: vec4<f32>, dpx: vec3<f32>, dpy: vec3<f32>, n: vec3<f32>, eye: vec3<f32>, to_sun: vec3<f32>) {
    let f = surf_frame(dpx, dpy, du.xy, du.zw, n);
    if !f.ok {
        return;
    }
    // (One map's heights: nothing of it is read at the pixel.)
    let h = surf_heights(*at, du.xy, du.zw, vec3<f32>(1.0));
    var q = *p;
    q.uv = *at;
    surf_parallax(&q, h, du.xy, du.zw, f, eye, to_sun, 1.0);
    let moved = q.uv - *at;
    *at = q.uv;
    let det = du.x * du.w - du.z * du.y;
    let a = (moved.x * du.w - du.z * moved.y) / det;
    let b = (du.x * moved.y - du.y * moved.x) / det;
    q.uv = (*p).uv + d.xy * a + d.zw * b;
    *p = q;
}

// The CPU path's vertex: two numbers of 4.12 in the weights' four bytes.
fn surf_under_tri(w: vec4<f32>) -> vec4<f32> {
    let b = round(w * 255.0);
    return vec4<f32>((b.x + b.y * 256.0) / 4096.0, (b.z + b.w * 256.0) / 4096.0, 0.0, 1.0);
}

// The GPU path's vertex: two numbers of 12.12, with a sign, in the bytes a
// still mesh has no joint in (`gpu_tnl::under_bytes`).
fn surf_under_mesh(skin: vec4<u32>, skin2: vec4<u32>) -> vec4<f32> {
    // (Sign extended by shifts: `extractBits` is `bitfieldExtract` in GLSL,
    // which ES 3.00, so WebGL2, doesn't have.)
    let u = bitcast<i32>((skin.x | (skin.y << 8u) | (skin.w << 16u)) << 8u) >> 8u;
    let v = bitcast<i32>((skin2.y | (skin2.z << 8u) | (skin2.w << 16u)) << 8u) >> 8u;
    return vec4<f32>(f32(u) / 4096.0, f32(v) / 4096.0, 0.0, 1.0);
}
