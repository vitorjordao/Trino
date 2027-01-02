//! Surfaces with maps (issue #365, ADR 0121) and surface palettes (issue
//! #367, ADR 0123): the pipelines of the draws that read a normal map, a
//! packed occlusion / roughness / metalness map or a height over their
//! texture and its layers, or a palette's surfaces by vertex, on both T&L
//! paths, in the base tier and in the linear one, with their HDR, MSAA and
//! linear-blend twins.
//!
//! Their modules are copies of the four that light per pixel, with the lines
//! that read the draw's own texel, normal, gloss and metal replaced by what
//! `surface.wgsl` finds there ([`patched`]): the modules every other draw uses
//! are not touched, and nothing here exists before the first surface is drawn
//! (or `PrecompileRequest::with_surfaces`).
//!
//! A surface with a parallax (issue #366, ADR 0122) marches the view ray
//! there too, and has entries that write the depth it shows (`*_depth`). A
//! palette's draws march over its surfaces' heights.
//!
//! What a surface doesn't use is not in its shader: a shader pays the
//! registers of all it links, taken or not, and the march cost every mapped
//! surface of a street 2 ms a frame. So the march is in the modules of the
//! surfaces with a parallax ([`Relief`]), a fourth slot, a projected one and
//! the waterline in those of the surfaces that have them ([`Fill::Ground`]),
//! and a palette in its own ([`Fill::Palette`]).
//!
//! A draw names its surface where others name their layers (`TexKey::layers`),
//! so what is recorded per triangle stays what it was: a segment or a mesh
//! call whose texture key is a surface's takes these pipelines and the group
//! with the maps. Only a draw lit per pixel does; any other keeps the
//! surface's layers and the pipelines of the plain draws.

use trino_core::surface_set::{NO_MAP, Parallax};
use trino_core::{SpriteId, Surface, SurfaceLayers, SurfaceSetting};

use super::blend::module;
use super::family::{Family, Filler};
use super::linear::{self, Maps, Terms};
use super::{MSAA_SAMPLES, OFFSCREEN_FORMAT, gpu_tnl};

/// The maps and what reads them, appended to each module.
const WGSL: &str = concat!(
    include_str!("surface_common.wgsl"),
    include_str!("surface.wgsl")
);

/// A ground's slots (#188), appended to [`WGSL`].
const GROUND_WGSL: &str = include_str!("surface_ground.wgsl");

/// A decal over a marched surface, appended to [`WGSL`] (ADR 0129 §8).
const UNDER_WGSL: &str = include_str!("surface_under.wgsl");

/// A palette's surfaces and what reads them.
pub(super) const PALETTE_WGSL: &str = concat!(
    include_str!("surface_common.wgsl"),
    include_str!("palette.wgsl")
);

/// What fills a pixel of these modules.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Fill {
    /// A surface's maps (`surface.wgsl`).
    Maps,
    /// A surface with a fourth slot, a projected one or the waterline
    /// (`SurfaceLayers::is_extended`): its maps and `surface_ground.wgsl`.
    Ground,
    /// A palette's surfaces (`palette.wgsl`).
    Palette,
    /// A decal over a marched surface (`Parallax::UNDER`): its maps, and the
    /// march over the height under it (`surface_under.wgsl`).
    Under,
}

impl Fill {
    pub(crate) const ALL: [Fill; 4] = [Fill::Maps, Fill::Ground, Fill::Palette, Fill::Under];

    /// What is appended to each module.
    fn wgsl(self) -> String {
        match self {
            Fill::Maps => WGSL.to_string(),
            Fill::Ground => ground_wgsl(),
            Fill::Palette => PALETTE_WGSL.to_string(),
            Fill::Under => under_wgsl(),
        }
    }

    /// The lines that find what the pixel shows (`sp`): `lit_by` picks the
    /// light set, `eye` and `to_sun` are read from it for the parallax, and
    /// `flat` is where a palette draw's number is ([`palette.wgsl`]).
    fn pixel(self, [lit_by, eye, to_sun, flat]: [&str; 4]) -> String {
        let maps = format!("surf_pixel(in.uv, in.world, in.normal, in.weights, {eye}, {to_sun})");
        let call = match self {
            Fill::Maps | Fill::Under => maps,
            // (The fourth weight, past the three the maps take.)
            Fill::Ground => {
                return format!(
                    "let lit_by = {lit_by};\n    ground_weight = in.weights.a;\n    \
                     let sp = {maps};"
                );
            }
            Fill::Palette => format!(
                "pal_pixel(in.uv, in.world, in.normal, in.weights, u32(round({flat})), \
                 {eye}, {to_sun})"
            ),
        };
        format!("let lit_by = {lit_by};\n    let sp = {call};")
    }

    /// What stands for the detail layer's sample: a palette draw has none.
    fn detail(self, scale: &str) -> String {
        match self {
            Fill::Maps | Fill::Ground | Fill::Under => {
                format!("surf_detail(sp.uv, in.uv, {scale})")
            }
            Fill::Palette => "vec4<f32>(1.0)".to_string(),
        }
    }
}

/// `source` with pieces of its function `name` replaced. Each is there once,
/// or the module it copies changed and this one has to follow.
fn patched(source: &str, name: &str, edits: &[(&str, &str)]) -> String {
    let start = source
        .find(&format!("\nfn {name}("))
        .unwrap_or_else(|| panic!("no function {name}"));
    let end = start + source[start..].find("\n}\n").expect("the function's end");
    let mut body = source[start..end].to_string();
    for (from, to) in edits {
        assert_eq!(body.matches(from).count(), 1, "{name}: {from}");
        body = body.replace(from, to);
    }
    [&source[..start], &body, &source[end..]].concat()
}

const BASE: &str = "let base = textureSample(t_sprite, s_sprite, in.uv);";
const LAYERED: &str = "let surf = layered(in.uv, base, in.weights, in.world);";
const RELIEF: &str = "layer_relief(in.normal, in.world, surf.w)";
/// What reads the pixel's base once `sp` is there.
const PIXEL_BASE: &str = "let base = sp.base;";

/// The base tier's sun highlight, and in the relief's own shadow (`surf_sun`).
const SUN_SHINE: &str = "* (1.0 - (*lset).sun_dir.w) * shine;";
const SUN_SHINE_SHADOWED: &str = "* (1.0 - (*lset).sun_dir.w) * shine * surf_sun;";

/// [`WGSL`] over a ground: its slots read by `ground_layered`, and what is
/// under the waterline shines.
pub(super) fn ground_wgsl() -> String {
    let source = [WGSL, GROUND_WGSL].concat();
    let source = patched(
        &source,
        "surf_pixel",
        &[(
            "surf_layered(p.uv, dx, dy, p.base, weights)",
            "ground_layered(SurfHere(p.uv, dx, dy, p.world, dpx, dpy, n), p.base, weights)",
        )],
    );
    patched(
        &source,
        "surf_gloss",
        &[(
            "return surf_or(map, draw);",
            "let g = surf_or(map, draw);\n    return g + (max(g, 0.8) - g) * surf_wet;",
        )],
    )
}

/// [`WGSL`] for a decal over a marched surface: the march is over the height
/// under it, by the coordinate in `weights.xy`, read through the layers'
/// repeating sampler (the decal's own is clamped). The march moves the
/// decal's coordinate, and what is read of the height is read where the
/// surface's ray ended: `at_uv`.
fn under_wgsl() -> String {
    let source = patched(
        WGSL,
        "surf_height_at",
        &[(
            "textureSampleLevel(t_surf_height, s_surf, uv, lod).r",
            "textureSampleLevel(t_surf_height, s_layer, uv, lod).r",
        )],
    );
    let source = patched(
        &source,
        "surf_pixel",
        &[
            (
                "var heights: SurfHeights;",
                "var heights: SurfHeights;
    var at_uv = paint.xy;
    let du = vec4<f32>(dpdx(paint.xy), dpdy(paint.xy));",
            ),
            (
                "if (maps & SURF_PARALLAX) != 0u {
        faded = surf_fade(length(eye - world));
        if faded < 1.0 {
            heights = surf_heights(uv, dx, dy, weights);
            surf_parallax(&p, heights, dx, dy, f, eye, to_sun, paint.a);
        }
    }",
                "if (maps & SURF_UNDER) != 0u {
        faded = surf_fade(length(eye - world));
        surf_under_march(&p, &at_uv, du, vec4<f32>(dx, dy), dpx, dpy, n, eye, to_sun);
    }",
            ),
            (
                "p.surf.w = textureSampleGrad(t_surf_height, s_surf, p.uv, dx, dy).r;",
                "p.surf.w = textureSampleGrad(t_surf_height, s_layer, at_uv, du.xy, du.zw).r;",
            ),
            (
                "let at = surf_height_at(heights, p.uv, dx, dy);
        let own = (vec2<f32>(surf_height_at(heights, p.uv + dx, dx, dy), surf_height_at(heights, p.uv + dy, dx, dy)) - at) * surf_params.relief.x;",
                "let at = surf_height_at(heights, at_uv, du.xy, du.zw);
        let own = (vec2<f32>(surf_height_at(heights, at_uv + du.xy, du.xy, du.zw), surf_height_at(heights, at_uv + du.zw, du.xy, du.zw)) - at) * surf_params.relief.x;",
            ),
        ],
    );
    source + UNDER_WGSL
}

/// A vertex function's line for [`Fill::Under`]: the weights are the
/// coordinate of the surface under the decal.
const UNDER_TRI: &str = "out.weights = surf_under_tri(in.weights);";
const UNDER_MESH: &str = "out.weights = surf_under_mesh(v.skin, v.skin2);";

/// What counts a CPU path's surface pipeline among the pass's switches: one
/// number per (`fill`, `rung`, `relief`, `slot`), from [`TRI_KEYS`] up.
pub(super) fn tri_key(fill: Fill, rung: usize, relief: Relief, slot: usize) -> u8 {
    let kind = (2 * fill as usize + rung) * Relief::COUNT + relief as usize;
    // (The largest is `TRI_KEYS + 5 * 31 + 4`.)
    TRI_KEYS + (5 * kind + slot) as u8
}

/// Past every other pipeline's number in the scene's passes (the largest is
/// 34), and low enough for every kind here in a `u8`.
const TRI_KEYS: u8 = 40;

/// `source` without the march: the lines between each `//#march` and its
/// `//#end` (each alone on its line, any number of blocks) are cut, so no
/// entry reaches a function of it. What they would have set stays as declared
/// (a surface read where the pixel is), so only code that is dead without a
/// parallax goes between them.
fn without_march(source: String) -> String {
    let mut out = String::with_capacity(source.len());
    let mut inside = false;
    for line in source.lines() {
        match line.trim() {
            "//#march" => {
                assert!(!inside, "a //#march inside another");
                inside = true;
            }
            "//#end" => {
                assert!(inside, "an //#end without its //#march");
                inside = false;
            }
            code => {
                assert!(
                    !code.contains("//#"),
                    "not a marker alone on its line: {code}"
                );
                if !inside {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
    assert!(!inside, "a //#march without its //#end");
    out
}

/// The entries that write depth: those that write it at all.
pub(crate) const DEPTH_SUFFIX: &str = "_depth";

/// `source` with, beside each of `entries`, one that returns the depth of
/// the point it shows too (`surf_depth`).
fn with_depth(source: String, entries: &[&str]) -> String {
    let mut added = String::new();
    for name in entries {
        let head = format!("@fragment\nfn {name}(");
        let start = source
            .find(&head)
            .unwrap_or_else(|| panic!("no entry {name}"))
            + head.len();
        let open = start
            + source[start..]
                .find(") -> @location(0) vec4<f32> {")
                .expect("a color");
        let body = open + source[open..].find('{').expect("a body");
        let end = body + source[body..].find("\n}\n").expect("the entry's end");
        let args = &source[start..open];
        let arg = args.split(':').next().unwrap_or_default().trim();
        added += &format!(
            "\nfn {name}_flat({args}) -> vec4<f32> {}\n}}\n\
             @fragment\nfn {name}{DEPTH_SUFFIX}({args}) -> SurfOut {{\n    \
             let color = {name}_flat({arg});\n    \
             return SurfOut(color, surf_depth({arg}.clip.z));\n}}\n",
            &source[body..end],
        );
    }
    source + &added
}

/// `fs_linear_cut` of a palette draw: its share of a change of level is over
/// the flat number, where the other draws have their gloss and detail.
fn palette_cut(source: &str) -> String {
    patched(
        source,
        "fs_linear_cut",
        &[(
            "let cut = (lin_bits(in.tint.w) >> 13u) | ((lin_bits(in.glow.w) >> 22u) << 11u);",
            "let cut = ((lin_bits(in.tint.w) >> 17u) & 63u) << 8u;",
        )],
    )
}

/// The linear tier's fragment over the maps or a palette.
fn linear_patched(source: &str, fill: Fill) -> String {
    let pixel = fill.pixel([
        "lin_bits(in.glow.w) & 31u",
        "lin_sets.sets[lit_by].eye.xyz",
        "lin_sets.sets[lit_by].to_sun.xyz",
        "in.tint.w",
    ]);
    let detail = fill.detail("detail_scale");
    // A palette draw's number is where the gloss and the detail's scale are.
    let scale = "let detail_scale = f32((packed >> 8u) & 31u);";
    let source = match fill {
        Fill::Maps | Fill::Ground | Fill::Under => source.to_string(),
        Fill::Palette => patched(
            &palette_cut(source),
            "linear_color",
            &[(scale, "let detail_scale = 0.0;")],
        ),
    };
    let lamps_seen = format!("{pixel}\n    var lamps_seen = 0xffffffffu;");
    patched(
        &source,
        "linear_color",
        &[
            // Before the lamps: their maps are asked about the point shown
            // ([`surf_lit_at`] takes it to the face the light crosses).
            ("var lamps_seen = 0xffffffffu;", lamps_seen.as_str()),
            (
                "lamp_visible(0u, in.world, g)",
                "lamp_visible(0u, surf_lit_at(sp.world, lamp_maps.lamps[0].pos.xyz - sp.world), g)",
            ),
            (
                "lamp_visible(1u, in.world, g)",
                "lamp_visible(1u, surf_lit_at(sp.world, lamp_maps.lamps[1].pos.xyz - sp.world), g)",
            ),
            (BASE, PIXEL_BASE),
            (
                "textureSample(t_detail, s_detail, in.uv * max(detail_scale, 1.0))",
                detail.as_str(),
            ),
            (LAYERED, "let surf = sp.surf;"),
            (RELIEF, "sp.normal"),
            (
                "let metal = f32((bits >> 14u) & 255u) / 255.0;",
                "let metal = surf_or(sp.metal, f32((bits >> 14u) & 255u) / 255.0);",
            ),
            (
                "max(f32(packed & 255u) / 255.0, wet * 0.9)",
                "max(surf_gloss(sp.gloss, f32(packed & 255u) / 255.0), wet * 0.9)",
            ),
            ("var visible = 1.0;", "var visible = sp.self_shadow;"),
            (
                "visible = sun_visible(in.world, g,",
                "visible *= sun_visible(surf_lit_at(sp.world, (*l).to_sun.xyz), g,",
            ),
            (
                "var rgb = emissive + albedo * lin_ambient(s, n) * given;",
                "var rgb = emissive + albedo * lin_ambient(s, n) * given * sp.occlusion;",
            ),
            (
                "(metal * (*l).up.w * given);",
                "(metal * (*l).up.w * given * sp.occlusion);",
            ),
            // What a surface mirrors comes from all around it, as the ambient
            // it stands in for does.
            (
                "(0.04) + (albedo - 0.04) * metal, metal);",
                "(0.04) + (albedo - 0.04) * metal, metal) * sp.occlusion;",
            ),
        ],
    )
}

/// The GPU path's vertex function `name` of a palette draw: its stream at
/// location 15 (`SurfVertex`) gives the weights and the flat number, which
/// takes the place of what `number` says.
fn palette_vertex(source: &str, name: &str, number: &str, also: &[(&str, &str)]) -> String {
    let head = format!("fn {name}(v: MeshIn, inst: InstIn)");
    let with = format!("fn {name}(v: MeshIn, inst: InstIn, @location(15) corner: vec2<u32>)");
    let mut edits = vec![
        (head.as_str(), with.as_str()),
        (
            "out.weights = m.weights;",
            "out.weights = pal_weights(corner);",
        ),
        (number, "pal_flat(corner.x, inst.palette.x),"),
        (
            "let m = mesh_vertex(v, inst);",
            "let m = mesh_vertex(pal_wet(v, corner.y), inst);",
        ),
    ];
    edits.extend_from_slice(also);
    // (`patched` starts past the name: the head is cut with it.)
    let at = source
        .find(&head)
        .unwrap_or_else(|| panic!("no function {name}"));
    let end = at + source[at..].find("\n}\n").expect("the function's end");
    let mut body = source[at..end].to_string();
    for (from, to) in edits {
        assert_eq!(body.matches(from).count(), 1, "{name}: {from}");
        body = body.replace(from, to);
    }
    [&source[..at], &body, &source[end..], PAL_WET].concat()
}

/// A painted instance's wet on the vertex color, before any light
/// (`trino_core::paint::wetted_color`'s arithmetic).
const PAL_WET: &str = "
fn pal_wet(v: MeshIn, masks: u32) -> MeshIn {
    var out = v;
    let k = 255u - ((masks >> 16u) & 255u);
    out.color = vec4<u32>((v.color.rgb * k + vec3<u32>(127u)) / 255u, v.color.a);
    return out;
}
";

/// The CPU path's module in the base tier. The sun's diffuse is in the vertex
/// colors: what the maps change of it is a gain (`surf_gain`).
pub(crate) fn tri_base_wgsl(webgl2: bool, fill: Fill) -> String {
    let scene = if webgl2 {
        super::depth_as_float(super::SCENE_WGSL)
    } else {
        super::SCENE_WGSL.to_string()
    };
    let pixel = fill.pixel([
        "u32(in.params.y + 0.5) & 31u",
        "light_sets.sets[lit_by].eye.xyz",
        "-light_sets.sets[lit_by].sun_dir.xyz",
        "in.params.x",
    ]);
    let pixel = format!("{pixel}\n    {PIXEL_BASE}");
    let detail = fill.detail("in.tex.y");
    let scene = match fill {
        Fill::Under => patched(
            &scene,
            "vs_tri_lit",
            &[("out.weights = in.weights;", UNDER_TRI)],
        ),
        _ => scene,
    };
    let lit = patched(
        &scene,
        "tri_lit_color",
        &[
            (BASE, pixel.as_str()),
            (LAYERED, "let surf = sp.surf;"),
            ("detail_texel(in.uv, in.tex)", detail.as_str()),
            (RELIEF, "sp.normal"),
            (
                "layer_relief_gain(
        in.normal,
        nr,",
                "surf_gain(
        sp,
        in.normal,",
            ),
        ],
    );
    patched(
        &lit,
        "shade_lit",
        &[
            (
                "let metal = f32(packed >> 13u) / 255.0;",
                "let metal = surf_or(surf_shine.y, f32(packed >> 13u) / 255.0);",
            ),
            (
                "max(in.params.x, wet * 0.9)",
                "max(surf_gloss(surf_shine.x, in.params.x), wet * 0.9)",
            ),
            (SUN_SHINE, SUN_SHINE_SHADOWED),
        ],
    ) + &fill.wgsl()
}

/// The GPU T&L path's module in the base tier.
pub(crate) fn mesh_base_wgsl(fill: Fill) -> String {
    let pixel = fill.pixel([
        "u32(in.params.y + 0.5) & 31u",
        "light_sets.sets[lit_by].eye.xyz",
        "-light_sets.sets[lit_by].sun_dir.xyz",
        "in.params.x",
    ]);
    let pixel = format!("{pixel}\n    {PIXEL_BASE}");
    let detail = fill.detail("in.params.z");
    let source = gpu_tnl::MESH_WGSL;
    let source = match fill {
        Fill::Maps | Fill::Ground => source.to_string(),
        Fill::Under => patched(
            source,
            "vs_mesh_lit",
            &[("out.weights = m.weights;", UNDER_MESH)],
        ),
        Fill::Palette => palette_vertex(
            source,
            "vs_mesh_lit",
            "f32((flags >> 8u) & 255u) / 255.0,",
            &[(
                "m.out.params.y,\n        m.out.params.z,",
                "0.0,\n        m.out.params.z,",
            )],
        ),
    };
    patched(
        &source,
        "mesh_lit_color",
        &[
            (BASE, pixel.as_str()),
            (LAYERED, "let surf = sp.surf;"),
            ("detail_factor(in.uv, in.params.z)", detail.as_str()),
            (RELIEF, "sp.normal"),
            (
                "let metal = f32(packed >> 13u) / 255.0;
    let gain = layer_relief_gain(
        in.normal,
        nr,
        -normalize((*lset).sun_dir.xyz),
        metal_ambient((*lset).sun_dir.w, metal),",
                "let lit_metal = f32(packed >> 13u) / 255.0;
    let metal = surf_or(sp.metal, lit_metal);
    let gain = surf_gain(
        sp,
        in.normal,
        -normalize((*lset).sun_dir.xyz),
        metal_ambient((*lset).sun_dir.w, lit_metal),",
            ),
            (
                "max(in.params.x, wet * 0.9)",
                "max(surf_gloss(sp.gloss, in.params.x), wet * 0.9)",
            ),
            // The relief's shadow is over the sun's highlight too.
            (SUN_SHINE, SUN_SHINE_SHADOWED),
        ],
    ) + &fill.wgsl()
}

/// The CPU path's module in the linear tier.
pub(crate) fn tri_linear_wgsl(webgl2: bool, terms: Terms, maps: Maps, fill: Fill) -> String {
    let mut source = maps.on(linear::tri_wgsl(webgl2, terms));
    if fill == Fill::Palette {
        // The number comes in the gloss's place and goes through as it is.
        source = patched(
            &source,
            "vs_tri_linear",
            &[
                ("let cut = floor(in.gloss * 0.5);", "let cut = 0.0;"),
                (
                    "lin_gloss_detail(in.gloss - cut * 2.0, f32(in.tex.y & 255u), u32(cut)),",
                    "in.gloss,",
                ),
            ],
        );
    }
    if fill == Fill::Under {
        let from = "out.weights = in.weights;";
        source = patched(&source, "vs_tri_linear", &[(from, UNDER_TRI)]);
    }
    linear_patched(&source, fill) + &fill.wgsl()
}

/// The GPU T&L path's module in the linear tier.
pub(crate) fn mesh_linear_wgsl(terms: Terms, maps: Maps, fill: Fill) -> String {
    let mut source = maps.on(linear::mesh_wgsl(terms));
    if fill == Fill::Palette {
        source = palette_vertex(
            &source,
            "vs_mesh_linear",
            "lin_gloss_detail(\n            f32((flags >> 8u) & 255u) / 255.0,\n            m.out.params.y,\n            mesh_cut(inst),\n        ),",
            &[(
                "pal_flat(corner.x, inst.palette.x),",
                "pal_flat(corner.x, inst.palette.x) + pal_share(mesh_cut(inst)),",
            )],
        );
    }
    if fill == Fill::Under {
        let from = "out.weights = m.weights;";
        source = patched(&source, "vs_mesh_linear", &[(from, UNDER_MESH)]);
    }
    linear_patched(&source, fill) + &fill.wgsl()
}

/// What the shader reads of a surface (`SurfParams`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct SurfUniform {
    head: [f32; 4],
    relief: [f32; 4],
    march: [f32; 4],
    size: [f32; 4],
    proj: [f32; 4],
}

const NORMAL: u32 = 1;
const ORM: u32 = 2;
const HEIGHT: u32 = 4;
const PARALLAX: u32 = 8;
const SHADOW: u32 = 16;
/// The map's height is the surface's under a decal (`surface_under.wgsl`):
/// not [`PARALLAX`], so that the debug views read the decal flat.
const UNDER: u32 = 128;

impl SurfUniform {
    pub(super) const SIZE: u64 = core::mem::size_of::<SurfUniform>() as u64;

    /// The uniform of `surface` over `layers` (the ones its group binds).
    /// `size` gives a map's texels, or `None` while it isn't loaded: a surface
    /// draws without it.
    pub(super) fn of(
        surface: &Surface,
        layers: Option<&SurfaceLayers>,
        size: impl Fn(SpriteId) -> Option<(u32, u32)>,
        level: SurfaceSetting,
    ) -> SurfUniform {
        let m = &surface.maps;
        let there = |id: SpriteId| id != NO_MAP && size(id).is_some();
        // A parallax marches the layers' heights, or the map's.
        let march = surface.parallax.filter(|p| {
            let heights = match layers {
                Some(_) => marchable(layers),
                None => there(m.height),
            };
            p.depth_mm > 0 && level != SurfaceSetting::Off && heights
        });
        // Under a decal the height is another surface's: marched, and
        // nothing else of the decal's is read from it.
        let under = surface.parallax.is_some_and(|p| p.is_under());
        // One relief at a time: the layers' blended height stands for the
        // whole surface, and a normal map holds its height's slopes already.
        // A marched height tilts the light by the depth it is marched by.
        let span = match layers {
            Some(l) => l.relief(),
            None if m.normal != NO_MAP => 0.0,
            None if let Some(p) = march => p.depth(),
            None if there(m.height) => m.relief(),
            None => 0.0,
        };
        let reads_height = layers.is_none() && span > 0.0;
        let maps = NORMAL * there(m.normal) as u32
            + ORM * there(m.orm) as u32
            + HEIGHT * reads_height as u32
            + match parallax_bits(march, level) {
                bits if under && bits & PARALLAX != 0 => bits - PARALLAX + UNDER,
                bits => bits,
            };
        let (relief, march) = parallax_terms(march, level);
        let height = size(m.height).unwrap_or((1, 1));
        SurfUniform {
            head: [
                m.normal_scale(),
                m.gloss as f32 / 255.0,
                m.metal as f32 / 255.0,
                maps as f32,
            ],
            relief: [span, relief[0], relief[1], relief[2]],
            march,
            size: [height.0 as f32, height.1 as f32, 0.0, 0.0],
            proj: projections(layers),
        }
    }

    /// The uniform of a palette's draw under `parallax` (binding 14 of its
    /// group): the march alone, over the palette's heights. All zero without
    /// one.
    pub(super) fn of_palette(parallax: Option<Parallax>, level: SurfaceSetting) -> SurfUniform {
        let march = parallax.filter(|p| p.depth_mm > 0 && level != SurfaceSetting::Off);
        let (relief, terms) = parallax_terms(march, level);
        SurfUniform {
            head: [0.0, 0.0, 0.0, parallax_bits(march, level) as f32],
            relief: [relief[0], relief[0], relief[1], relief[2]],
            march: terms,
            ..bytemuck::Zeroable::zeroed()
        }
    }

    pub(super) fn buffer(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::Buffer {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-surface-params"),
            size: Self::SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buf, 0, bytemuck::bytes_of(self));
        buf
    }
}

/// The `head.w` bits of a march.
fn parallax_bits(march: Option<Parallax>, level: SurfaceSetting) -> u32 {
    let shades = march.is_some_and(|p| p.casts_shadow() && level == SurfaceSetting::High);
    PARALLAX * march.is_some() as u32 + SHADOW * shades as u32
}

/// A march's depth and fade (`relief.yzw`) and `march`.
fn parallax_terms(march: Option<Parallax>, level: SurfaceSetting) -> ([f32; 3], [f32; 4]) {
    let (depth, fade, steps) = march.map_or((0.0, (0.0, 1.0), 0), |p| {
        let steps = p.steps.clamp(Parallax::MIN_STEPS, Parallax::MAX_STEPS);
        (p.depth(), p.fade(), steps)
    });
    (
        [depth, fade.0, 1.0 / (fade.1 - fade.0).max(1e-3)],
        [
            steps as f32,
            Parallax::SHADOW_STEPS as f32,
            level.level() as f32,
            0.0,
        ],
    )
}

/// Whether a parallax is marched over `layers`: the march reads three slots
/// by the mesh's UVs, so with a fourth or a projected one there is none
/// (`scene check` refuses the material).
pub(super) fn marchable(layers: Option<&SurfaceLayers>) -> bool {
    layers.is_none_or(|l| l.fourth.is_none() && projections(Some(l)).iter().all(|&c| c == 0.0))
}

/// `Projection::code` of each slot, the fourth last.
fn projections(layers: Option<&SurfaceLayers>) -> [f32; 4] {
    let Some(l) = layers else {
        return [0.0; 4];
    };
    let [a, b, c] = l.layers;
    [a, b, c, l.fourth].map(|s| s.map_or(0.0, |s| s.projection.code() as f32))
}

/// The maps' places in the group.
pub(super) const MAP_BINDINGS: [u32; 3] = [10, 11, 12];
pub(super) const PARAMS_BINDING: u32 = 13;
pub(super) const SAMPLER_BINDING: u32 = 15;
/// The fourth slot's picture, in a surface's layout only.
pub(super) const LAYER3_BINDING: u32 = 14;

/// The textures' layout of a draw with a surface: every other 3D draw's
/// entries, and the maps.
pub(super) fn surf_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let mut entries = super::tex3d_entries().to_vec();
    entries.extend(MAP_BINDINGS.map(super::tex_entry));
    entries.push(super::tex_entry(LAYER3_BINDING));
    entries.push(uniform_entry(SurfUniform::SIZE));
    entries.push(super::sampler_entry(SAMPLER_BINDING));
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-surface-bgl"),
        entries: &entries,
    })
}

/// The textures' layout of a palette's draw: every other 3D draw's entries,
/// the two arrays, the dirt and the palette's numbers.
pub(super) fn pal_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let array = |binding| {
        let mut entry = super::tex_entry(binding);
        if let wgpu::BindingType::Texture { view_dimension, .. } = &mut entry.ty {
            *view_dimension = wgpu::TextureViewDimension::D2Array;
        }
        entry
    };
    let mut entries = super::tex3d_entries().to_vec();
    entries.extend([
        array(MAP_BINDINGS[0]),
        array(MAP_BINDINGS[1]),
        super::tex_entry(MAP_BINDINGS[2]),
    ]);
    entries.push(uniform_entry(super::palette::UNIFORM_BYTES));
    let mut march = uniform_entry(SurfUniform::SIZE);
    march.binding = LAYER3_BINDING;
    entries.push(march);
    entries.push(super::sampler_entry(SAMPLER_BINDING));
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-palette-bgl"),
        entries: &entries,
    })
}

fn uniform_entry(size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: PARAMS_BINDING,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    }
}

/// Which set of pipelines a draw with a surface needs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Variant {
    pub fill: Fill,
    /// `None`: the base tier; else the linear one's rung, and the shadow
    /// maps it reads beyond the sun's one.
    pub linear: Option<(Terms, Maps)>,
    /// Returning linear color, for a target that blends in linear light.
    pub blend: bool,
    /// Over the post stack's float target.
    pub hdr: bool,
    /// 4× MSAA.
    pub ms: bool,
    pub relief: Relief,
}

/// How a surface's pipelines read its height (ADR 0122): what the surface
/// doesn't use is not in its shader.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Relief {
    /// No parallax: read at the pixel, and nothing of the march in the module.
    Flat,
    /// The view ray is marched to where it meets the height.
    March,
    /// Marched, and writing the depth of what it shows (`write_depth`).
    Depth,
    /// Marched, of a surface with no layers and no shadow of its own: its
    /// shader has neither. The picture is the march's; the module needs
    /// fewer registers, so the GPU runs more of its pixels at once (ADR
    /// 0122 §12). Maps alone ([`Fill::Maps`]).
    Plain,
}

impl Relief {
    pub(crate) const ALL: [Relief; 4] = [Relief::Flat, Relief::March, Relief::Depth, Relief::Plain];
    pub(crate) const COUNT: usize = Self::ALL.len();

    /// Whether its module has the march.
    fn marches(self) -> bool {
        self != Relief::Flat
    }

    /// Which of a fill's modules it takes: the flat one, the march's (the
    /// depth entries are in it) or the plain march's.
    fn module(self) -> usize {
        match self {
            Relief::Flat => 0,
            Relief::March | Relief::Depth => 1,
            Relief::Plain => 2,
        }
    }
}

/// The base tier, and the linear one's rungs with each set of maps.
const TIERS: usize = 1 + Maps::ALL.len() * Terms::COUNT;

impl Variant {
    const PER_FILL: usize = Relief::COUNT * 8;
    const PER_TIER: usize = Self::PER_FILL * Fill::ALL.len();
    pub(crate) const COUNT: usize = TIERS * Self::PER_TIER;

    fn tier(linear: Option<(Terms, Maps)>) -> usize {
        match linear {
            None => 0,
            Some((terms, maps)) => 1 + terms as usize * Maps::ALL.len() + maps.index(),
        }
    }

    pub(crate) fn slot(self) -> usize {
        Self::tier(self.linear) * Self::PER_TIER
            + self.fill as usize * Self::PER_FILL
            + self.relief as usize * 8
            + self.blend as usize * 4
            + self.hdr as usize * 2
            + self.ms as usize
    }

    /// Every one, in the order of their slots.
    pub(crate) fn all() -> impl Iterator<Item = Variant> {
        (0..Self::COUNT).map(|i| Variant {
            fill: Fill::ALL[(i / Self::PER_FILL) % Fill::ALL.len()],
            linear: (i / Self::PER_TIER).checked_sub(1).map(|t| {
                let sets = Maps::ALL.len();
                (Terms::ALL[t / sets], Maps::ALL[t % sets])
            }),
            blend: i & 4 != 0,
            hdr: i & 2 != 0,
            ms: i & 1 != 0,
            relief: Relief::ALL[(i / 8) % Relief::COUNT],
        })
    }

    fn format(self, float: wgpu::TextureFormat) -> wgpu::TextureFormat {
        if self.blend {
            super::blend::format(self.hdr, float)
        } else if self.hdr {
            float
        } else {
            OFFSCREEN_FORMAT
        }
    }

    fn samples(self) -> u32 {
        if self.ms { MSAA_SAMPLES } else { 1 }
    }
}

/// Pipelines of one [`Variant`].
pub(crate) struct SurfacePipes {
    /// The CPU path's triangles: opaque, blended, added, cut, multiplied
    /// (`batch::TriKind::surface_slot`).
    pub tri: Family<5>,
    /// The GPU path's, in `gpu_tnl::linear_slot` order.
    pub mesh: Family<{ gpu_tnl::LINEAR_MESH_PIPES }>,
}

impl SurfacePipes {
    pub fn adopt(&self, built: &SurfacePipes) {
        self.tri.adopt(&built.tri);
        self.mesh.adopt(&built.mesh);
    }

    pub fn families(&self) -> [Filler; 2] {
        [self.tri.filler(), self.mesh.filler()]
    }
}

/// What builds them, on a warm-up's threads too.
#[derive(Clone)]
pub(crate) struct SurfaceSource {
    webgl2: bool,
    /// By [`Fill`], the CPU path's layout and the GPU path's; by tier (base,
    /// linear).
    base: [[wgpu::PipelineLayout; 2]; 2],
    linear: Option<[[wgpu::PipelineLayout; 2]; 2]>,
}

/// `MeshIn`'s march weight into the weights' alpha, which no layer of a
/// surface that marches reads (a ground's fourth slot weighs by it, and does
/// not march). A palette draw's is its occlusion: its strip is said by the
/// triangle (`pal_flat`).
/// (`gpu_tnl::MARCH_MARK` is the joint no skeleton has.)
const MARCH_WEIGHT: &str = "out.weights = vec4<f32>(
        m.weights.rgb,
        select(1.0, 1.0 - f32(v.skin2.y) / 255.0, v.skin.w == 255u),
    );";

/// The CPU path's module and the GPU path's. Only a parallax's `relief` has
/// the march and the entries that write depth.
fn surface_wgsl(
    webgl2: bool,
    linear: Option<(Terms, Maps)>,
    blend: bool,
    fill: Fill,
    relief: Relief,
) -> [String; 2] {
    let sources = match linear {
        None => [tri_base_wgsl(webgl2, fill), mesh_base_wgsl(fill)],
        Some((terms, maps)) => [
            tri_linear_wgsl(webgl2, terms, maps, fill),
            mesh_linear_wgsl(terms, maps, fill),
        ],
    };
    let sources = if blend {
        sources.map(|s| super::blend::twin(&s))
    } else {
        sources
    };
    if !relief.marches() {
        return sources.map(without_march);
    }
    // (After the twin: the depth entries return what the entries do.)
    let [tri, mesh] = match relief {
        Relief::Plain if fill != Fill::Palette => sources.map(|s| plain_march(&s)),
        _ => sources,
    };
    // Under a march, a mesh's vertex says how much of the depth is left to it
    // (`gpu_tnl::MARCH_MARK`); the CPU path's triangles carry it in the same
    // alpha already.
    let (entry, entry_of) = match linear {
        None => ("vs_mesh_lit", "out.weights = m.weights;"),
        Some(_) => ("vs_mesh_linear", "out.weights = m.weights;"),
    };
    let mesh = match fill {
        // (A decal's weights are the coordinate under it.)
        Fill::Palette | Fill::Under => mesh,
        Fill::Maps | Fill::Ground => patched(&mesh, entry, &[(entry_of, MARCH_WEIGHT)]),
    };
    match linear {
        None => [
            with_depth(tri, &["fs_tri_lit", "fs_tri_lit_cut"]),
            with_depth(mesh, &["fs_mesh_lit", "fs_mesh_lit_cut"]),
        ],
        Some(_) => [tri, mesh].map(|s| with_depth(s, &["fs_linear", "fs_linear_cut"])),
    }
}

/// `source` with the march of a surface that has no layers and no shadow of
/// its own ([`Relief::Plain`]): both are dead at run time for it, and cut so
/// that the driver holds no registers for them.
fn plain_march(source: &str) -> String {
    let heights = patched(
        source,
        "surf_height_at",
        &[("if !h.layered {", "if true {")],
    );
    let shadow = "if (maps & SURF_SHADOW) != 0u && sun_long > 1e-8 {";
    patched(&heights, "surf_parallax", &[(shadow, "if false {")])
}

/// `groups`: the globals', the textures' and the lights' layouts.
fn layouts(
    device: &wgpu::Device,
    [globals, textures, lights]: [&wgpu::BindGroupLayout; 3],
) -> [wgpu::PipelineLayout; 2] {
    let layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: groups,
            immediate_size: 0,
        })
    };
    let tnl = gpu_tnl::tnl_bgl(device);
    [
        layout(
            "trino-surface-tri-layout",
            &[Some(globals), Some(textures), Some(lights)],
        ),
        layout(
            "trino-surface-mesh-layout",
            &[Some(globals), Some(textures), Some(&tnl), Some(lights)],
        ),
    ]
}

impl SurfaceSource {
    /// `textures`: the layout of each [`Fill`]'s textures.
    fn new(
        device: &wgpu::Device,
        [globals, lights]: [&wgpu::BindGroupLayout; 2],
        textures: [&wgpu::BindGroupLayout; 2],
        webgl2: bool,
    ) -> SurfaceSource {
        SurfaceSource {
            webgl2,
            base: textures.map(|t| layouts(device, [globals, t, lights])),
            linear: None,
        }
    }

    pub(crate) fn shaders(
        &self,
        device: &wgpu::Device,
        linear: Option<(Terms, Maps)>,
        blend: bool,
        fill: Fill,
        relief: Relief,
    ) -> [wgpu::ShaderModule; 2] {
        let [tri, mesh] = surface_wgsl(self.webgl2, linear, blend, fill, relief);
        [
            module(device, "surface_tri.wgsl", tri),
            module(device, "surface_mesh.wgsl", mesh),
        ]
    }

    pub(crate) fn build(
        &self,
        device: &wgpu::Device,
        [tri_shader, mesh_shader]: &[wgpu::ShaderModule; 2],
        v: Variant,
        float: wgpu::TextureFormat,
    ) -> SurfacePipes {
        let (format, samples) = (v.format(float), v.samples());
        let (layouts, (vs_tri, mut fs_tri), (vs_mesh, fs_mesh)) = match v.linear {
            None => (
                &self.base,
                (
                    "vs_tri_lit",
                    ["fs_tri_lit", "fs_tri_lit_cut", "fs_tri_lit_mul"],
                ),
                (
                    "vs_mesh_lit",
                    ["fs_mesh_lit", "fs_mesh_lit_cut", "fs_mesh_lit_mul"],
                ),
            ),
            Some(_) => {
                let fs = ["fs_linear", "fs_linear_cut", "fs_linear_mul"];
                (
                    self.linear.as_ref().expect("the linear tier's layouts"),
                    ("vs_tri_linear", fs),
                    ("vs_mesh_linear", fs),
                )
            }
        };
        // The draws that write depth: the opaque and the cut ones.
        let depth = v.relief == Relief::Depth;
        let deep: Option<[&'static str; 2]> = depth.then_some(match v.linear {
            None => ["fs_mesh_lit_depth", "fs_mesh_lit_cut_depth"],
            Some(_) => ["fs_linear_depth", "fs_linear_cut_depth"],
        });
        if depth && v.linear.is_none() {
            fs_tri = ["fs_tri_lit_depth", "fs_tri_lit_cut_depth", "fs_tri_lit_mul"];
        } else if depth {
            fs_tri = ["fs_linear_depth", "fs_linear_cut_depth", "fs_linear_mul"];
        }
        // (A blended draw writes none; a decal over a surface that writes
        // depth is tested where that surface is, so its blended draws give
        // the depth of what they show too.)
        let under = depth && v.fill == Fill::Under;
        let flat = match v.linear {
            _ if under => fs_tri[0],
            None => "fs_tri_lit",
            Some(_) => "fs_linear",
        };
        let palette = v.fill == Fill::Palette;
        let [tri_layout, mesh_layout] = &layouts[palette as usize];
        let (dev, layout, shader) = (device.clone(), tri_layout.clone(), tri_shader.clone());
        let tri = Family::new(move |i| {
            let alpha = wgpu::BlendState::ALPHA_BLENDING;
            let (fs, write, blend) = [
                (fs_tri[0], true, alpha),
                (flat, false, alpha),
                (flat, false, super::ADDITIVE),
                (fs_tri[1], true, alpha),
                (fs_tri[2], false, super::MULTIPLY),
            ][i];
            let entries = (vs_tri, fs);
            super::lit_tri_pipeline(
                &dev,
                &layout,
                &shader,
                entries,
                (format, samples),
                write,
                blend,
            )
        });
        let mesh = gpu_tnl::surface_pipelines(
            device,
            mesh_layout,
            mesh_shader,
            (vs_mesh, fs_mesh, deep),
            samples,
            format,
            (palette, under),
        );
        SurfacePipes { tri, mesh }
    }
}

/// The two T&L paths' modules of one tier, by [`Fill`], then by
/// [`Relief::module`].
type TierModules = [[Option<[wgpu::ShaderModule; 2]>; 3]; Fill::ALL.len()];

/// What the renderer keeps to draw surfaces, from the first one on.
pub(super) struct SurfaceGpu {
    /// The layout of a surface's textures ([`surf_bgl`]).
    pub bgl: wgpu::BindGroupLayout,
    /// A palette's ([`pal_bgl`]).
    pub pal_bgl: wgpu::BindGroupLayout,
    source: SurfaceSource,
    /// By tier, then plain or returning linear color, then [`Fill`], then
    /// [`Relief::module`]. (Both tables are on the heap: 76 KB inside the
    /// renderer, which is moved by value, ended the 1 MB stack of a Windows
    /// game's main thread.)
    shaders: Vec<[TierModules; 2]>,
    /// By [`Variant::slot`].
    pipes: Vec<Option<SurfacePipes>>,
}

impl SurfaceGpu {
    /// `globals` and `lights`: those groups' layouts.
    pub(super) fn new(
        device: &wgpu::Device,
        [globals, lights]: [&wgpu::BindGroupLayout; 2],
        webgl2: bool,
    ) -> SurfaceGpu {
        let (bgl, pal_bgl) = (surf_bgl(device), pal_bgl(device));
        SurfaceGpu {
            source: SurfaceSource::new(device, [globals, lights], [&bgl, &pal_bgl], webgl2),
            bgl,
            pal_bgl,
            shaders: (0..TIERS).map(|_| Default::default()).collect(),
            pipes: (0..Variant::COUNT).map(|_| None).collect(),
        }
    }

    /// The linear tier's layouts too (`sets`: its light sets').
    pub(super) fn with_linear(
        &mut self,
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        sets: &wgpu::BindGroupLayout,
    ) {
        if self.source.linear.is_none() {
            let textures = [&self.bgl, &self.pal_bgl];
            self.source.linear = Some(textures.map(|t| layouts(device, [globals, t, sets])));
        }
    }

    pub(super) fn source(&self) -> SurfaceSource {
        self.source.clone()
    }

    pub(super) fn pipes(&self, v: Variant) -> Option<&SurfacePipes> {
        self.pipes[v.slot()].as_ref()
    }

    pub(super) fn ensure(&mut self, device: &wgpu::Device, v: Variant, float: wgpu::TextureFormat) {
        if self.pipes(v).is_some() {
            return;
        }
        let slot = &mut self.shaders[Variant::tier(v.linear)][v.blend as usize];
        let shaders = slot[v.fill as usize][v.relief.module()].get_or_insert_with(|| {
            let source = &self.source;
            source.shaders(device, v.linear, v.blend, v.fill, v.relief)
        });
        self.pipes[v.slot()] = Some(self.source.build(device, shaders, v, float));
    }

    pub(super) fn install(&mut self, v: Variant, pipes: SurfacePipes) {
        match &self.pipes[v.slot()] {
            Some(there) => there.adopt(&pipes),
            None => self.pipes[v.slot()] = Some(pipes),
        }
    }

    /// Put the pipelines over the float scene aside, and take the other
    /// precision's from there.
    pub(super) fn swap_hdr(&mut self, parked: &mut Vec<Option<SurfacePipes>>) {
        parked.resize_with(Variant::COUNT, || None);
        for (i, (mine, other)) in self.pipes.iter_mut().zip(parked).enumerate() {
            if i & 2 != 0 {
                std::mem::swap(mine, other);
            }
        }
    }

    pub(super) fn built_over_float(&self, slot: usize) -> bool {
        slot & 2 != 0 && self.pipes.get(slot).is_some_and(Option::is_some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::SurfaceMaps;

    /// Every module, as the browsers and the others read it.
    fn modules(webgl2: bool) -> Vec<(String, String)> {
        let mut all = Vec::new();
        for fill in Fill::ALL {
            all.push((format!("{fill:?} tri"), tri_base_wgsl(webgl2, fill), fill));
            all.push((format!("{fill:?} mesh"), mesh_base_wgsl(fill), fill));
            for terms in Terms::ALL {
                for maps in Maps::ALL {
                    let name = format!("{terms:?}, {maps:?}");
                    all.push((
                        format!("{fill:?} tri, {name}"),
                        tri_linear_wgsl(webgl2, terms, maps, fill),
                        fill,
                    ));
                    all.push((
                        format!("{fill:?} mesh, {name}"),
                        mesh_linear_wgsl(terms, maps, fill),
                        fill,
                    ));
                }
            }
        }
        let flat: Vec<_> = all
            .iter()
            .map(|(name, s, fill)| {
                let flat = without_march(s.clone());
                (format!("{name}, no march"), flat, *fill)
            })
            .collect();
        // The plain march: maps alone take it.
        let plain: Vec<_> = all
            .iter()
            .filter(|(_, _, fill)| *fill == Fill::Maps)
            .map(|(name, s, fill)| (format!("{name}, plain march"), plain_march(s), *fill))
            .collect();
        all.extend(flat);
        all.extend(plain);
        all.into_iter().map(|(name, s, _)| (name, s)).collect()
    }

    #[test]
    fn webgl2_translates_every_module_and_its_twin() {
        for (name, source) in modules(true) {
            for (kind, source) in [
                ("", source.clone()),
                (" twin", super::super::blend::twin(&source)),
            ] {
                super::super::webgl2_tests::glsl_es_300(&source)
                    .unwrap_or_else(|e| panic!("{name}{kind}: {e}"));
            }
        }
    }

    /// What WebGL2 gives a fragment: 16 textures. Counted in the modules, so
    /// that the next map knows what is left.
    #[test]
    fn a_surface_reads_at_most_sixteen_textures() {
        for (name, source) in modules(false) {
            let count = source
                .lines()
                .filter(|l| l.contains("@group(") && l.contains(": texture_"))
                .filter(|l| !l.contains("t_scene_depth"))
                .count();
            assert!(count <= 16, "{name}: {count} textures");
        }
    }

    /// The tiers the modules are built for.
    fn tiers() -> Vec<Option<(Terms, Maps)>> {
        let mut tiers = vec![None];
        tiers.extend(
            Maps::ALL
                .iter()
                .flat_map(|&m| Terms::ALL.map(|t| Some((t, m)))),
        );
        tiers
    }

    /// The names of the functions and variables of `source` some entry point
    /// reaches.
    fn linked(source: &str) -> Vec<String> {
        use naga::compact::{KeepUnused, compact};
        let mut module = naga::front::wgsl::parse_str(source).expect("wgsl");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("a valid module");
        compact(&mut module, KeepUnused::No);
        let functions = module.functions.iter().filter_map(|f| f.1.name.clone());
        let globals = module.global_variables.iter();
        functions
            .chain(globals.filter_map(|g| g.1.name.clone()))
            .collect()
    }

    /// The march's functions in `fill`'s modules: all of the parallax's parts
    /// of `surface_common.wgsl` and of the fill's own file.
    fn march_functions(fill: Fill) -> Vec<&'static str> {
        let part = |source: &'static str| {
            source
                .split_once("// --- parallax ---")
                .expect("its header")
                .1
        };
        let (own, end) = match fill {
            Fill::Maps | Fill::Ground | Fill::Under => {
                (include_str!("surface.wgsl"), "fn surf_pixel(")
            }
            Fill::Palette => (include_str!("palette.wgsl"), "fn pal_turn("),
        };
        let own = part(own).split_once(end).expect("what follows it").0;
        let parts = [part(include_str!("surface_common.wgsl")), own];
        let named = |l: &'static str| Some(l.strip_prefix("fn ")?.split_once('(')?.0);
        parts
            .into_iter()
            .flat_map(str::lines)
            .filter_map(named)
            .collect()
    }

    /// What a surface doesn't use is not in its shader: a module without a
    /// parallax links no function of the march and writes no depth.
    #[test]
    fn a_surface_without_parallax_links_no_march() {
        for fill in Fill::ALL {
            let march = march_functions(fill);
            let (pixel, heights) = match fill {
                Fill::Maps | Fill::Ground | Fill::Under => ("surf_pixel", "surf_heights"),
                Fill::Palette => ("pal_pixel", "pal_heights"),
            };
            for name in [heights, "surf_height_at", "surf_march", "surf_depth"] {
                assert!(march.contains(&name), "{fill:?}: {march:?}");
            }
            for webgl2 in [false, true] {
                for (linear, blend) in tiers().into_iter().flat_map(|t| [(t, false), (t, true)]) {
                    let what = format!("{fill:?} {linear:?} {blend}");
                    for source in surface_wgsl(webgl2, linear, blend, fill, Relief::Flat) {
                        let there = linked(&source);
                        assert!(there.iter().any(|f| f == pixel), "{what}: {there:?}");
                        let found: Vec<_> = there
                            .iter()
                            .filter(|f| march.contains(&f.as_str()))
                            .collect();
                        assert!(found.is_empty(), "{what}: {found:?}");
                    }
                    // (The names above are the march's: a parallax links them.)
                    for relief in [Relief::March, Relief::Depth, Relief::Plain] {
                        for source in surface_wgsl(webgl2, linear, blend, fill, relief) {
                            let there = linked(&source);
                            for name in &march {
                                let has = there.iter().any(|f| f == name);
                                // (The depth's is the depth entries' alone.)
                                let wanted = *name != "surf_depth" || relief == Relief::Depth;
                                assert!(has || !wanted, "{what}: no {name}");
                            }
                        }
                    }
                }
            }
        }
    }

    /// A surface of three slots by the mesh's UV, and a palette, link nothing
    /// of a ground's fourth slot, projections or waterline (#188): those are
    /// in a ground's modules alone.
    #[test]
    fn a_surface_of_three_slots_links_no_ground() {
        const GROUND: [&str; 5] = [
            "ground_layered",
            "surf_reads",
            "t_layer3",
            "ground_weight",
            "surf_wet",
        ];
        for webgl2 in [false, true] {
            for (linear, blend) in tiers().into_iter().flat_map(|t| [(t, false), (t, true)]) {
                for (fill, relief) in Fill::ALL
                    .into_iter()
                    .flat_map(|f| Relief::ALL.map(|r| (f, r)))
                {
                    for source in surface_wgsl(webgl2, linear, blend, fill, relief) {
                        let there = linked(&source);
                        for name in GROUND {
                            let has = there.iter().any(|f| f == name);
                            let what = format!("{fill:?} {linear:?} {blend}: {name}");
                            assert_eq!(has, fill == Fill::Ground, "{what}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_cpu_paths_surface_pipelines_have_a_number_each() {
        let mut seen = std::collections::BTreeSet::new();
        for fill in Fill::ALL {
            for rung in 0..2 {
                for relief in Relief::ALL {
                    for slot in 0..5 {
                        let key = tri_key(fill, rung, relief, slot);
                        assert!(
                            key >= TRI_KEYS && seen.insert(key),
                            "{fill:?} {relief:?} {key}"
                        );
                    }
                }
            }
        }
        assert_eq!(seen.len(), Fill::ALL.len() * 2 * Relief::ALL.len() * 5);
    }

    /// Two reliefs share a compiled module only where their sources are one.
    #[test]
    fn reliefs_of_one_module_are_of_one_source() {
        let terms = Some((Terms::ALL[0], Maps::ALL[0]));
        for fill in Fill::ALL {
            for linear in [None, terms] {
                let sources = Relief::ALL.map(|r| surface_wgsl(false, linear, false, fill, r));
                for (a, of_a) in Relief::ALL.iter().zip(&sources) {
                    for (b, of_b) in Relief::ALL.iter().zip(&sources) {
                        if a.module() == b.module() {
                            assert!(of_a == of_b, "{fill:?} {linear:?}: {a:?} and {b:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_march_is_cut_between_its_markers_alone() {
        let cut = |s: &str| without_march(s.to_string());
        assert_eq!(cut("a\nb\n"), "a\nb\n");
        assert_eq!(
            cut("a\n  //#march\nb\n  //#end\nc\n//#march\nd\n//#end\n"),
            "a\nc\n"
        );
        for bad in [
            "//#march\n//#march\n//#end\n//#end\n",
            "//#march\na\n",
            "a\n//#end\n",
            "a //#march\nb\n//#end\n",
            "//#marsh\n",
        ] {
            assert!(std::panic::catch_unwind(|| cut(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_variants_have_a_slot_each() {
        let mut seen = std::collections::HashSet::new();
        for (i, v) in Variant::all().enumerate() {
            assert_eq!(v.slot(), i, "{v:?}");
            assert!(seen.insert(v), "twice: {v:?}");
        }
        // Every fill with every rung and set of maps, and the base tier.
        let tiers = 1 + Terms::COUNT * Maps::ALL.len();
        assert_eq!(seen.len(), Fill::ALL.len() * tiers * Relief::ALL.len() * 8);
    }

    #[test]
    fn the_uniform_says_which_maps_are_loaded_and_whose_height_counts() {
        let id = |p| SpriteId::from_path(p);
        let (n, o, h) = (id("n"), id("o"), id("h"));
        let all = |_| Some((64, 32));
        let of = |s: &Surface,
                  l: Option<&SurfaceLayers>,
                  size: &dyn Fn(SpriteId) -> Option<(u32, u32)>| {
            SurfUniform::of(s, l, size, SurfaceSetting::Medium)
        };
        let set = Surface::of(SurfaceMaps::new(n, o).with_height(h, 20));
        let u = of(&set, None, &all);
        assert_eq!(
            u.head[3] as u32,
            NORMAL | ORM,
            "a normal map has the slopes"
        );
        assert_eq!(u.relief[0], 0.0);
        assert_eq!(u.march[2], 2.0);
        assert_eq!(u.size[..2], [64.0, 32.0]);

        let bump = Surface::of(SurfaceMaps::NONE.with_height(h, 20));
        let u = of(&bump, None, &all);
        assert_eq!(u.head[3] as u32, HEIGHT);
        assert_eq!(u.relief[0], 0.02);

        let some = |id: SpriteId| (id != n && id != h).then_some((4, 4));
        assert_eq!(of(&set, None, &some).head[3] as u32, ORM, "what is there");
        assert_eq!(of(&bump, None, &some), {
            let mut u = of(&bump, None, &|_| None);
            u.size = [1.0, 1.0, 0.0, 0.0];
            u
        });

        static L: SurfaceLayers = SurfaceLayers::painted().with_relief(5);
        let u = of(&bump, Some(&L), &all);
        assert_eq!((u.head[3] as u32, u.relief[0]), (0, 0.005), "the layers'");
    }
}
