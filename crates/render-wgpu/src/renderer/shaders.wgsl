// Sprite pass: instanced quads onto the internal offscreen framebuffer.
// Instance layout must match batch.rs::Instance (stride 56).

struct Globals {
    // Internal framebuffer resolution in pixels.
    screen: vec2<f32>,
    // 0 = native, 1 = N64 look (3-point filtering + RGBA5551 dither).
    look: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct VsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) pos: vec2<f32>,   // top-left corner, pixels
    @location(1) size: vec2<f32>,  // final size, pixels (scale pre-applied)
    @location(2) rotation: f32,    // radians, around sprite center
    @location(3) uv0: vec2<f32>,
    @location(4) uv1: vec2<f32>,
    @location(5) tint: vec4<f32>,
    @location(6) bilinear: f32,    // 1 = read between texels, inside uv0..uv1
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
    // The texture coordinates the draw may read between (low, high).
    @location(2) @interpolate(flat) bounds: vec4<f32>,
};

// No bounds: far past any coordinate, so the clamp returns it as it is.
const UNBOUNDED: vec4<f32> = vec4<f32>(-1.0e9, -1.0e9, 1.0e9, 1.0e9);

@vertex
fn vs_sprite(in: VsIn) -> VsOut {
    // Triangle-strip corners: (0,0) (1,0) (0,1) (1,1).
    let corner = vec2<f32>(f32(in.vi & 1u), f32(in.vi >> 1u));
    let center = in.pos + in.size * 0.5;
    let local = (corner - vec2<f32>(0.5, 0.5)) * in.size;
    let c = cos(in.rotation);
    let s = sin(in.rotation);
    let rotated = vec2<f32>(local.x * c - local.y * s, local.x * s + local.y * c);
    let p = center + rotated;
    // Pixel space (Y-down, origin top-left) to NDC.
    let ndc = vec2<f32>(p.x / globals.screen.x * 2.0 - 1.0, 1.0 - p.y / globals.screen.y * 2.0);

    var out: VsOut;
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = mix(in.uv0, in.uv1, corner);
    out.tint = in.tint;
    // A flip swaps uv0 and uv1: the bounds are in order either way.
    let region = vec4<f32>(min(in.uv0, in.uv1), max(in.uv0, in.uv1));
    out.bounds = select(UNBOUNDED, region, in.bilinear > 0.5);
    return out;
}

@group(1) @binding(0) var t_sprite: texture_2d<f32>;
@group(1) @binding(1) var s_sprite: sampler;

// Where a sprite pixel reads its texture. A bilinear read half a texel or more
// inside the bounds weighs no texel past them; bounds narrower than a texel
// read their middle.
fn sprite_uv(in: VsOut) -> vec2<f32> {
    let half_texel = vec2<f32>(0.5, 0.5) / vec2<f32>(textureDimensions(t_sprite));
    let inset = min(half_texel, (in.bounds.zw - in.bounds.xy) * 0.5);
    return clamp(in.uv, in.bounds.xy + inset, in.bounds.zw - inset);
}

// N64 three-point bilinear: the RDP interpolates the 3 texels of the
// triangle half that contains the sample point, not a 2x2 quad — the
// source of the "N64 smear" on magnified textures.
fn sample_3point(uv: vec2<f32>) -> vec4<f32> {
    let dims = textureDimensions(t_sprite);
    let st = uv * vec2<f32>(dims) - vec2<f32>(0.5, 0.5);
    let base = floor(st);
    let f = st - base;
    let b = vec2<i32>(base);
    let hi = vec2<i32>(dims) - vec2<i32>(1, 1);
    let lo = vec2<i32>(0, 0);
    let t00 = textureLoad(t_sprite, clamp(b, lo, hi), 0);
    let t10 = textureLoad(t_sprite, clamp(b + vec2<i32>(1, 0), lo, hi), 0);
    let t01 = textureLoad(t_sprite, clamp(b + vec2<i32>(0, 1), lo, hi), 0);
    let t11 = textureLoad(t_sprite, clamp(b + vec2<i32>(1, 1), lo, hi), 0);
    if f.x + f.y < 1.0 {
        return t00 + f.x * (t10 - t00) + f.y * (t01 - t00);
    }
    return t11 + (1.0 - f.x) * (t01 - t11) + (1.0 - f.y) * (t10 - t11);
}

// 16-bit framebuffer write, as the RDP does it (angrylion-rdp-plus
// rdp/dither.c): per channel, 8-bit c rounds up to the next multiple of 8
// when its low 3 bits exceed the magic-square dither value, then keeps the
// top 5 bits; alpha is 1 bit. Stored expanded like a 5551 readback
// ((c5 << 3) | (c5 >> 2)), which is what the N64 golden dumps decode to.
fn quantize_5551(color: vec4<f32>, px: vec2<u32>) -> vec4<f32> {
    var magic = array<f32, 16>(
        0.0, 6.0, 1.0, 7.0,
        4.0, 2.0, 5.0, 3.0,
        3.0, 5.0, 2.0, 4.0,
        7.0, 1.0, 6.0, 0.0,
    );
    let m = magic[(px.y % 4u) * 4u + (px.x % 4u)];
    let c8 = floor(clamp(color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0 + 0.5);
    let hi = floor(c8 / 8.0);
    let up = select(vec3<f32>(0.0), vec3<f32>(1.0), c8 - hi * 8.0 > vec3<f32>(m));
    let c5 = min(hi + up, vec3<f32>(31.0));
    let a = select(0.0, 1.0, color.a >= 0.5);
    return vec4<f32>(expand5(c5), a);
}

// 5-bit channel values -> the stored 8-bit expansion, normalized.
fn expand5(c5: vec3<f32>) -> vec3<f32> {
    return (c5 * 8.0 + floor(c5 / 4.0)) / 255.0;
}

@fragment
fn fs_sprite(in: VsOut) -> @location(0) vec4<f32> {
    // Sampled unconditionally: textureSample requires uniform control flow.
    let plain = textureSample(t_sprite, s_sprite, sprite_uv(in)) * in.tint;
    var c = plain;
    if globals.look == 1u {
        c = sample_3point(in.uv) * in.tint;
    }
    // fill_rect (UVs at the -2 sentinel): a flat color blended with its own
    // alpha — the RDP blends with the fragment's full-precision alpha; only
    // the stored color is 5551.
    if in.uv.x < -1.0 {
        if globals.look == 1u {
            let q = quantize_5551(in.tint, vec2<u32>(in.clip.xy));
            return vec4<f32>(q.rgb, in.tint.a);
        }
        return in.tint;
    }
    if globals.look == 1u {
        return quantize_5551(c, vec2<u32>(in.clip.xy));
    }
    return plain;
}

// Translucent outlined text (`draw_text_fx`): the glyph and its eight
// outline copies overlap, and blending each would pile their alpha up. So the
// copies first write, in the destination's alpha alone, how much of what is
// behind each covered pixel keeps (`tint.a`; the glyphs after the outline, so
// they win), then paint each of those pixels once: the paint pipeline blends
// by the destination's alpha and sets it back to 1. A texel counts as covered
// from half alpha up.
@fragment
fn fs_fade_mark(in: VsOut) -> @location(0) vec4<f32> {
    if textureSample(t_sprite, s_sprite, in.uv).a < 0.5 {
        discard;
    }
    return vec4<f32>(0.0, 0.0, 0.0, in.tint.a);
}

@fragment
fn fs_fade_paint(in: VsOut) -> @location(0) vec4<f32> {
    let t = textureSample(t_sprite, s_sprite, in.uv);
    if t.a < 0.5 {
        discard;
    }
    var rgb = t.rgb * in.tint.rgb;
    if globals.look == 1u {
        rgb = quantize_5551(vec4<f32>(rgb, 1.0), vec2<u32>(in.clip.xy)).rgb;
    }
    return vec4<f32>(rgb, 1.0);
}

// Both at once, into a layer of its own over a scene without an alpha
// (once.rs): the marks' draws, so the last one over a pixel wins, with its
// color and how much of it lands.
@fragment
fn fs_fade_layer(in: VsOut) -> @location(0) vec4<f32> {
    let t = textureSample(t_sprite, s_sprite, in.uv);
    if t.a < 0.5 {
        discard;
    }
    return vec4<f32>(t.rgb * in.tint.rgb, 1.0 - in.tint.a);
}

// Free-form 2D triangles (`draw_triangles_2d`, tri2d.rs): a color and a
// texel per corner, over the sprites' texture group. Untextured ones sample
// the 1x1 white texture.
struct Tri2dIn {
    @location(0) pos: vec2<f32>,   // pixels, internal resolution
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

@vertex
fn vs_tri2d(in: Tri2dIn) -> VsOut {
    let ndc = vec2<f32>(
        in.pos.x / globals.screen.x * 2.0 - 1.0,
        1.0 - in.pos.y / globals.screen.y * 2.0,
    );
    var out: VsOut;
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = in.uv;
    out.tint = in.color;
    out.bounds = UNBOUNDED;
    return out;
}

@fragment
fn fs_tri2d(in: VsOut) -> @location(0) vec4<f32> {
    let plain = textureSample(t_sprite, s_sprite, in.uv) * in.tint;
    if globals.look == 1u {
        // The N64 look on the native profile (`TRINO_LOOK=n64`).
        let c = sample_3point(in.uv) * in.tint;
        return vec4<f32>(quantize_5551(c, vec2<u32>(in.clip.xy)).rgb, c.a);
    }
    return plain;
}

// ---------------------------------------------------------------------------
// Triangle pass (3D): screen-space triangles produced by the engine's
// software T&L (trino_core::render3d): lit vertex colors × one texture per
// segment (a 1x1 white texture when untextured). Same offscreen target and
// N64-look quantization as sprites.

struct TriIn {
    @location(0) pos: vec2<f32>,   // pixels, internal resolution
    @location(1) color: vec4<f32>,
    @location(2) depth: f32,       // normalized (0 = near), z-buffer value
    @location(3) w: f32,           // view depth (textured) or 1.0
    @location(4) uv: vec2<f32>,
    // x: 1 = point filter (else the N64 look's 3-point); y: the detail
    // layer's UV scale (0 = none).
    @location(10) tex: vec2<u32>,
    // The weights a vertex gives its draw's layers (white: the control's).
    @location(11) weights: vec4<f32>,
};

struct TriOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) tex: vec2<f32>,
    @location(3) weights: vec3<f32>,
};

// The detail layer of a 3D draw (group 1 with the texture; white when the
// draw has none).
@group(1) @binding(2) var t_detail: texture_2d<f32>;
@group(1) @binding(3) var s_detail: sampler;

@vertex
fn vs_tri(in: TriIn) -> TriOut {
    let ndc = vec2<f32>(
        in.pos.x / globals.screen.x * 2.0 - 1.0,
        1.0 - in.pos.y / globals.screen.y * 2.0,
    );
    var out: TriOut;
    // Scaling by w undoes itself in the perspective divide but makes the
    // rasterizer interpolate varyings perspective-correctly (textured
    // triangles carry their view depth; untextured ones w = 1 = affine).
    out.clip = vec4<f32>(ndc, in.depth, 1.0) * in.w;
    out.color = in.color;
    out.uv = in.uv;
    out.tex = vec2<f32>(in.tex);
    out.weights = in.weights.rgb;
    return out;
}

// `edge`: the texture stops at its edges (`DrawFlags::CLAMP`).
fn wrap_texel(p: vec2<i32>, dims: vec2<i32>, edge: bool) -> vec2<i32> {
    if edge {
        return clamp(p, vec2<i32>(0), dims - vec2<i32>(1));
    }
    return ((p % dims) + dims) % dims;
}

// 3-point sampling for wrapping (tiled) 3D textures.
fn sample_3point_wrap(uv: vec2<f32>) -> vec4<f32> {
    return sample_3point_wrap_in(t_sprite, uv, false);
}

// The RDP's point sampling of a wrapping texture (`FILTER_POINT`).
fn sample_point_wrap(t: texture_2d<f32>, uv: vec2<f32>, edge: bool) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(t));
    return textureLoad(t, wrap_texel(vec2<i32>(floor(uv * vec2<f32>(dims))), dims, edge), 0);
}

// The N64 look's texel: point or 3-point, by the draw's filter.
fn sample_n64(t: texture_2d<f32>, uv: vec2<f32>, point: bool, edge: bool) -> vec4<f32> {
    if point {
        return sample_point_wrap(t, uv, edge);
    }
    return sample_3point_wrap_in(t, uv, edge);
}

// The detail layer's factor (white without one).
fn detail_texel(uv: vec2<f32>, tex: vec2<f32>) -> vec4<f32> {
    let d = textureSample(t_detail, s_detail, uv * max(tex.y, 1.0));
    if tex.y > 0.0 {
        return vec4<f32>(d.rgb, 1.0);
    }
    return vec4<f32>(1.0);
}

fn sample_3point_wrap_in(t: texture_2d<f32>, uv: vec2<f32>, edge: bool) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(t));
    let st = uv * vec2<f32>(dims) - vec2<f32>(0.5, 0.5);
    let base = floor(st);
    let f = st - base;
    let b = vec2<i32>(base);
    let t00 = textureLoad(t, wrap_texel(b, dims, edge), 0);
    let t10 = textureLoad(t, wrap_texel(b + vec2<i32>(1, 0), dims, edge), 0);
    let t01 = textureLoad(t, wrap_texel(b + vec2<i32>(0, 1), dims, edge), 0);
    let t11 = textureLoad(t, wrap_texel(b + vec2<i32>(1, 1), dims, edge), 0);
    if f.x + f.y < 1.0 {
        return t00 + f.x * (t10 - t00) + f.y * (t01 - t00);
    }
    return t11 + (1.0 - f.x) * (t01 - t11) + (1.0 - f.y) * (t10 - t11);
}

// Billboards: clamped sampling of a sprite region (no bleeding from the
// neighbouring flipbook frame).
// Transparent texels are cut out (alpha test, like the N64/3DS paths), so
// they neither cover nor write depth over what is behind them.
@fragment
fn fs_tri_clamp(in: TriOut) -> @location(0) vec4<f32> {
    let texel = textureSample(t_sprite, s_sprite, in.uv);
    var c = texel * in.color;
    if globals.look == 1u {
        c = sample_3point(in.uv) * in.color;
    }
    if texel.a < 0.5 {
        discard;
    }
    if globals.look == 1u {
        return quantize_5551(c, vec2<u32>(in.clip.xy));
    }
    return c;
}

// A triangle's color before the N64 look stores it: the texel (the RDP's
// 3-point sample in that look) times the vertex color and the detail layer.
fn tri_color(in: TriOut) -> vec4<f32> {
    // Sampled unconditionally: textureSample requires uniform control flow.
    let detail = detail_texel(in.uv, in.tex);
    // The draw's surface layers over its texture (layers.wgsl; the base
    // alone without them, and always on the console looks).
    let base = textureSample(t_sprite, s_sprite, in.uv);
    let surf = layered(in.uv, base, vec4<f32>(in.weights, 1.0), vec3<f32>(0.0));
    let plain = vec4<f32>(surf.rgb, base.a) * in.color * detail;
    if globals.look == 1u {
        let mode = u32(in.tex.x + 0.5);
        let point = (mode & 1u) != 0u;
        var d = vec4<f32>(1.0);
        if in.tex.y > 0.0 {
            d = vec4<f32>(sample_n64(t_detail, in.uv * in.tex.y, point, false).rgb, 1.0);
        }
        return sample_n64(t_sprite, in.uv, point, (mode & 2u) != 0u) * in.color * d;
    }
    return plain;
}

// `Blend::Multiply` (ADR 0085): what the frame is multiplied by, white where
// the draw's alpha is 0, and never past white (a float target would take it).
// `blend::twin` mixes in linear light instead.
fn mul_mix(c: vec4<f32>) -> vec4<f32> {
    let by = min(c.rgb, vec3<f32>(1.0));
    return vec4<f32>(mix(vec3<f32>(1.0), by, c.a), 1.0);
}

// Where a cutout draw's alpha is cut (ADR 0085): halfway below `first`, the
// first alpha (0..=255) it keeps, so no rounding decides for a texel.
fn cut_at(first: u32) -> f32 {
    return select((f32(first) - 0.5) / 255.0, 0.5, first == 128u);
}

@fragment
fn fs_tri(in: TriOut) -> @location(0) vec4<f32> {
    let c = tri_color(in);
    if globals.look == 1u {
        return quantize_5551(c, vec2<u32>(in.clip.xy));
    }
    return c;
}

// A draw under `Renderer::set_alpha_cutoff` (`fs_mesh_cut`): the first alpha
// it keeps is above the texture's mode bits.
@fragment
fn fs_tri_cut(in: TriOut) -> @location(0) vec4<f32> {
    let c = tri_color(in);
    if c.a < cut_at(u32(in.tex.x + 0.5) >> 8u) {
        discard;
    }
    if globals.look == 1u {
        return quantize_5551(vec4<f32>(c.rgb, 1.0), vec2<u32>(in.clip.xy));
    }
    return vec4<f32>(c.rgb, 1.0);
}

@fragment
fn fs_tri_mul(in: TriOut) -> @location(0) vec4<f32> {
    return mul_mix(tri_color(in));
}

// Additive triangles (`Blend::Add`, ADR 0043 §2; the pipeline adds
// `src·a`). The N64 look keeps the full alpha, as the RDP's additive
// blender weighs by the combiner's alpha (like `fs_shadow`); no cutout, so
// a soft spark stays soft.
@fragment
fn fs_tri_add(in: TriOut) -> @location(0) vec4<f32> {
    let c = tri_color(in);
    if globals.look == 1u {
        let q = quantize_5551(c, vec2<u32>(in.clip.xy));
        return vec4<f32>(q.rgb, c.a);
    }
    return c;
}

@fragment
fn fs_tri_clamp_add(in: TriOut) -> @location(0) vec4<f32> {
    let texel = textureSample(t_sprite, s_sprite, in.uv);
    if globals.look == 1u {
        let c = sample_3point(in.uv) * in.color;
        let q = quantize_5551(c, vec2<u32>(in.clip.xy));
        return vec4<f32>(q.rgb, c.a);
    }
    return texel * in.color;
}

// Blob and planar shadows, blended (shadow.rs): the shadow color times the
// blob texture (white for planar ones). The N64 look samples like the RDP
// and, as the RDP does, blends with the full alpha and stores 5551.
@fragment
fn fs_shadow(in: TriOut) -> @location(0) vec4<f32> {
    // Sampled unconditionally: textureSample requires uniform control flow.
    let c = textureSample(t_sprite, s_sprite, in.uv) * in.color;
    if globals.look == 1u {
        let n = sample_3point(in.uv) * in.color;
        let q = quantize_5551(n, vec2<u32>(in.clip.xy));
        return vec4<f32>(q.rgb, n.a);
    }
    return c;
}

// Planar shadows drawn once per pixel (shadow.rs): `mark` keeps 1 - the
// shadow's strength in the target's alpha (blended with Min: the strongest
// over overlaps), `apply` blends the shadow color by it (OneMinusDstAlpha,
// DstAlpha) and resets the alpha to 1, so later fragments there are no-ops.
@fragment
fn fs_shadow_mark(in: TriOut) -> @location(0) vec4<f32> {
    let a = textureSample(t_sprite, s_sprite, in.uv).a * in.color.a;
    return vec4<f32>(0.0, 0.0, 0.0, 1.0 - a);
}

@fragment
fn fs_shadow_apply(in: TriOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color.rgb, 1.0);
}

// ---------------------------------------------------------------------------
// Lit triangle pass: the per-pixel lighting tier (native profile). The
// vertex color already holds ambient + the global light's diffuse (per
// vertex, like every target); this pass adds the local lights' diffuse,
// specular highlights and wetness per pixel. Layout: batch.rs::TriVertex,
// lights.rs::GpuSet.

struct GpuLight {
    pos_radius: vec4<f32>,
    color_spot: vec4<f32>,
    dir_cos: vec4<f32>,
    cone: vec4<f32>,
};

struct LightSet {
    sun_dir: vec4<f32>,    // xyz: direction the light travels; w: ambient
    sun_color: vec4<f32>,  // rgb; w: wetness
    eye: vec4<f32>,        // xyz: camera; w: local light count
    lights: array<GpuLight, 8>,
};

struct LightSets {
    sets: array<LightSet, 29>,
};

@group(2) @binding(0) var<uniform> light_sets: LightSets;

struct LitIn {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) depth: f32,
    @location(3) w: f32,
    @location(4) uv: vec2<f32>,
    @location(5) world: vec3<f32>,
    @location(6) normal: vec3<f32>,
    @location(7) base: vec4<f32>,
    @location(8) gloss: f32,
    @location(9) light_set: f32,
    @location(10) tex: vec2<u32>,
    @location(11) weights: vec4<f32>,
};

struct LitOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
    @location(3) normal: vec3<f32>,
    @location(4) base: vec4<f32>,
    @location(5) @interpolate(flat) params: vec2<f32>,
    @location(6) @interpolate(flat) tex: vec2<f32>,
    @location(7) weights: vec4<f32>,
};

@vertex
fn vs_tri_lit(in: LitIn) -> LitOut {
    let ndc = vec2<f32>(
        in.pos.x / globals.screen.x * 2.0 - 1.0,
        1.0 - in.pos.y / globals.screen.y * 2.0,
    );
    var out: LitOut;
    // Always the true view depth: world positions and normals interpolate
    // perspective-correctly (a light pool on a big floor stays round).
    out.clip = vec4<f32>(ndc, in.depth, 1.0) * in.w;
    out.color = in.color;
    out.uv = in.uv;
    out.world = in.world;
    out.normal = in.normal;
    out.base = in.base;
    out.params = vec2<f32>(in.gloss, in.light_set);
    out.tex = vec2<f32>(in.tex);
    out.weights = in.weights;
    return out;
}

// Blinn-Phong lobe for gloss 0..1: tighter and stronger as it rises.
fn specular(n: vec3<f32>, l: vec3<f32>, v: vec3<f32>, gloss: f32) -> f32 {
    let h = normalize(l + v);
    let e = mix(8.0, 256.0, gloss * gloss);
    // Energy-ish normalization keeps tight lobes from vanishing.
    return pow(max(dot(n, h), 0.0), e) * gloss * (e + 8.0) / 64.0;
}

// `nr`: the normal the relief tilted (`layer_relief`; the interpolated one
// without relief), `gain`: the sun's diffuse it gains over the flat normal.
fn shade_lit(in: LitOut, texel: vec4<f32>, nr: vec3<f32>, gain: f32) -> vec4<f32> {
    var c = in.color * texel;
    if dot(in.normal, in.normal) < 1e-8 {
        return c; // unlit draw
    }
    c = vec4<f32>(c.rgb * gain, c.a);
    // The set index, the mask of the lights that reach this draw and its
    // metal.
    let packed = u32(in.params.y + 0.5);
    // Pointers, never `let` copies: a copied set puts its lights in private
    // memory, which a dynamic index then reads back from scratch per pixel.
    let lset = &light_sets.sets[packed & 31u];
    let mask = (packed >> 5u) & 255u;
    let metal = f32(packed >> 13u) / 255.0;
    let n = normalize(nr);
    let albedo = in.base.rgb * texel.rgb;
    let v = normalize((*lset).eye.xyz - in.world);
    // Wet: surfaces facing up darken and turn glossy.
    let wet = (*lset).sun_color.w * smoothstep(0.55, 0.9, n.y);
    let gloss = liquid_gloss(max(in.params.x, wet * 0.9));
    // The normal the highlights see.
    let nh = liquid_normal(n);
    var rgb = c.rgb * (1.0 - 0.4 * wet);
    // A metal's highlights take its color, and the lights' diffuse fades
    // (`trino_core::surface`; both factors are exactly 1 without metal).
    let alb = albedo * (1.0 - 0.4 * wet) * (1.0 - metal);
    let shine = vec3<f32>(1.0) + (albedo - vec3<f32>(1.0)) * metal;
    // The global light's highlight (its diffuse is in the vertex color).
    let ls = -normalize((*lset).sun_dir.xyz);
    if gloss > 0.0 && dot(n, ls) > 0.0 {
        rgb += (*lset).sun_color.rgb * specular(nh, ls, v, gloss) * (1.0 - (*lset).sun_dir.w) * shine;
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
        rgb += alb * cs.rgb * att * ndl;
        if gloss > 0.0 && ndl > 0.0 {
            rgb += cs.rgb * att * specular(nh, l, v, gloss) * shine;
        }
    }
    return vec4<f32>(rgb, c.a);
}

fn tri_lit_color(in: LitOut) -> vec4<f32> {
    // Sampled unconditionally: textureSample requires uniform control flow.
    let base = textureSample(t_sprite, s_sprite, in.uv);
    let surf = layered(in.uv, base, in.weights, in.world);
    let texel = vec4<f32>(surf.rgb, base.a * liquid_whole) * detail_texel(in.uv, in.tex);
    // The relief (derivatives: uniform control flow too).
    let nr = layer_relief(in.normal, in.world, surf.w);
    let packed = u32(in.params.y + 0.5);
    let lset = &light_sets.sets[packed & 31u];
    let gain = layer_relief_gain(
        in.normal,
        nr,
        -normalize((*lset).sun_dir.xyz),
        metal_ambient((*lset).sun_dir.w, f32(packed >> 13u) / 255.0),
    );
    return shade_lit(in, texel, nr, gain);
}

@fragment
fn fs_tri_lit(in: LitOut) -> @location(0) vec4<f32> {
    let c = tri_lit_color(in);
    if globals.look == 1u {
        return quantize_5551(c, vec2<u32>(in.clip.xy));
    }
    return c;
}

@fragment
fn fs_tri_lit_cut(in: LitOut) -> @location(0) vec4<f32> {
    let c = tri_lit_color(in);
    if c.a < cut_at(u32(in.tex.x + 0.5) >> 8u) {
        discard;
    }
    if globals.look == 1u {
        return quantize_5551(vec4<f32>(c.rgb, 1.0), vec2<u32>(in.clip.xy));
    }
    return vec4<f32>(c.rgb, 1.0);
}

@fragment
fn fs_tri_lit_mul(in: LitOut) -> @location(0) vec4<f32> {
    return mul_mix(tri_lit_color(in));
}

// ---------------------------------------------------------------------------
// Water pass (ADR 0015): translucent, depth-tested without writing depth,
// drawn after the batch's other triangles. The vertices are the engine's
// displaced, lit water vertices (trino_core::water) with their surface
// (world position, normal, unlit color) and their water set (water.rs).
// The sets, the scene's depth and the shading are `water.wgsl`, appended to
// this module (and to the GPU T&L path's water module).
// - fs_water_vertex: the console tiers (N64 look, 3DS profile): the two
//   flowing layers blended half and half times the vertex color, like the
//   N64's 2-cycle combiner and the 3DS's TexEnv stages.
// - fs_water: the per-pixel tier (native): `water_shade`.

@fragment
fn fs_water_vertex(in: LitOut) -> @location(0) vec4<f32> {
    let ws = &water_sets.sets[u32(in.params.y + 0.5) & 7u];
    let scale = in.tex.y;
    let duv = water_detail_uv(in.uv, scale, (*ws).detail.yz);
    // Sampled unconditionally: textureSample requires uniform control flow.
    var t0 = textureSample(t_sprite, s_sprite, in.uv);
    var t1 = textureSample(t_detail, s_detail, duv);
    if globals.look == 1u {
        let point = in.tex.x > 0.5;
        t0 = sample_n64(t_sprite, in.uv, point, false);
        t1 = sample_n64(t_detail, duv, point, false);
    }
    var texel = t0.rgb;
    if scale > 0.0 {
        texel = mix(t0.rgb, t1.rgb, 0.5);
    }
    let c = vec4<f32>(in.color.rgb * texel, in.color.a);
    if globals.look == 1u {
        // The RDP blends with the full alpha; the stored color is 5551.
        let q = quantize_5551(c, vec2<u32>(in.clip.xy));
        return vec4<f32>(q.rgb, c.a);
    }
    return c;
}

@fragment
fn fs_water(in: LitOut) -> @location(0) vec4<f32> {
    let si = u32(in.params.y + 0.5) & 7u;
    return water_shade(si, in.world, in.uv, in.base, in.tex.y, in.clip.xy);
}

// ---------------------------------------------------------------------------
// Blit pass: offscreen framebuffer -> window surface, nearest-neighbor.
// Integer scaling and letterboxing are done with the render-pass viewport.

struct BlitOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blit(@builtin(vertex_index) vi: u32) -> BlitOut {
    // Fullscreen triangle.
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    var out: BlitOut;
    out.clip = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}

@group(0) @binding(0) var t_frame: texture_2d<f32>;
@group(0) @binding(1) var s_frame: sampler;

@fragment
fn fs_blit(in: BlitOut) -> @location(0) vec4<f32> {
    return textureSample(t_frame, s_frame, in.uv);
}

// N64 Video Interface dedither ("restore") filter, as angrylion-rdp-plus
// implements it (vi/restore.c): for each channel, the pixel's 5-bit value
// x8 plus, for each of its 8 neighbours, +1 if the neighbour's 5-bit value
// is higher and -1 if lower (on top of the stored expansion, see
// quantize_5551).
fn vi_c5(c: vec4<f32>) -> vec3<f32> {
    return floor(floor(clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0 + 0.5) / 8.0);
}

@fragment
fn fs_vi_dedither(in: BlitOut) -> @location(0) vec4<f32> {
    let p = vec2<i32>(in.clip.xy);
    let hi = vec2<i32>(textureDimensions(t_frame)) - vec2<i32>(1, 1);
    let center = textureLoad(t_frame, p, 0);
    let c5 = vi_c5(center);
    var sum = vec3<f32>(0.0);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            if dx == 0 && dy == 0 {
                continue;
            }
            let q = clamp(p + vec2<i32>(dx, dy), vec2<i32>(0, 0), hi);
            sum += sign(vi_c5(textureLoad(t_frame, q, 0)) - c5);
        }
    }
    return vec4<f32>(clamp(expand5(c5) + sum / 255.0, vec3<f32>(0.0), vec3<f32>(1.0)), center.a);
}
