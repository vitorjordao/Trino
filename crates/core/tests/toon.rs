//! Stylized toon shading (`trino_core::toon`, issue #400, ADR 0115):
//! CPU reference functions for `Ramp` and `HullOutline`, `ToonSurface`
//! packing/interning, `LayersId` tagging, `ModelParams` size invariant, and
//! `TOON` TMDL section parsing + validation.

use trino_core::render3d::{Mesh, MeshError, TMDL_MAGIC};
use trino_core::scene::{SceneNode, node_liquid, node_surfaces, node_toon};
use trino_core::toon::{TOON_BYTES, TOON_FLAG_NORMALS, decode_smooth_normal, encode_smooth_normal};
use trino_core::{
    Caps, Color, HullOutline, LayersId, Liquid, LiquidSurface, ModelId, ModelParams, OutlineWidth,
    Ramp, RampBias, Renderer, SpriteId, SubmeshSurface, ToonSurface, Transform3, Vec2, Vec3,
};

const EPS: f32 = 1e-5;

#[track_caller]
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < EPS, "{a} != {b}");
}

#[test]
fn model_params_and_anim_ref_do_not_grow() {
    assert_eq!(core::mem::size_of::<ModelParams>(), 144);
    assert_eq!(core::mem::size_of::<LayersId>(), 2);
}

#[test]
fn caps_toon_is_pc_and_web_only() {
    const {
        assert!(Caps::PC.toon);
        assert!(Caps::WEB.toon);
        assert!(!Caps::N64.toon);
        assert!(!Caps::N64_EXPANDED.toon);
        assert!(!Caps::N3DS.toon);
        assert!(!Caps::N3DS_NEW.toon);
    }
}

#[test]
fn layers_id_partitions_layers_toon_and_liquids() {
    assert_eq!(LayersId::NONE.layer(), None);
    assert_eq!(LayersId::NONE.toon(), None);
    assert_eq!(LayersId::NONE.liquid(), None);

    assert_eq!(LayersId(1).layer(), Some(0));
    assert_eq!(LayersId(1).toon(), None);
    assert_eq!(LayersId(1).liquid(), None);

    for i in [0, 1, 42, LayersId::MAX - 1] {
        let t = LayersId::of_toon(i);
        assert!(!t.is_none());
        assert_eq!(t.toon(), Some(i));
        assert_eq!(t.liquid(), None);
        assert_eq!(t.layer(), None);

        let l = LayersId::of_liquid(i);
        assert!(!l.is_none());
        assert_eq!(l.liquid(), Some(i));
        assert_eq!(l.toon(), None);
        assert_eq!(l.layer(), None);
    }
    assert!(LayersId::of_toon(LayersId::MAX).is_none());
    assert!(LayersId::of_toon(usize::MAX).is_none());
}

#[test]
fn ramp_mix_smoothsteps_around_threshold_and_supports_hard_edge() {
    let r = Ramp {
        shade: Color::rgb(185, 138, 143),
        at: 0.45,
        soft: 0.05,
        bias: RampBias::None,
    };
    near(r.mix(0.0), 0.0);
    near(r.mix(0.40), 0.0);
    // Midpoint is exactly 0.5.
    near(r.mix(0.45), 0.5);
    // Quarter of the 0.10 span: t = 0.25 -> 3/16 - 2/64 = 0.15625.
    near(r.mix(0.425), 0.15625);
    near(r.mix(0.50), 1.0);
    near(r.mix(1.0), 1.0);

    // Hard step when soft == 0.
    let hard = Ramp { soft: 0.0, ..r };
    assert_eq!(hard.mix(0.449), 0.0);
    assert_eq!(hard.mix(0.45), 1.0);
}

#[test]
fn ramp_vertex_bias_shifts_threshold_and_byte_128_is_exact_zero() {
    assert_eq!(Ramp::bias_from_byte(128), 0.0);
    assert_eq!(Ramp::byte_from_unit(0.5), 128);
    assert_eq!(Ramp::byte_from_unit(0.0), 0);
    assert_eq!(Ramp::byte_from_unit(1.0), 255);
    assert_eq!(Ramp::bias_from_byte(0), -1.0);

    let r = Ramp {
        shade: Color::rgb(128, 128, 128),
        at: 0.45,
        soft: 0.0,
        bias: RampBias::Vertex,
    };
    // Neck painted 0 -> shift -1.0 -> threshold 1.45 -> shaded even at full diffuse.
    assert_eq!(r.mix_biased(1.0, Ramp::bias_from_byte(0)), 0.0);
    // Neutral byte 128 -> unchanged threshold 0.45.
    assert_eq!(r.mix_biased(0.44, Ramp::bias_from_byte(128)), 0.0);
    assert_eq!(r.mix_biased(0.46, Ramp::bias_from_byte(128)), 1.0);
    // Always-lit vertex 255 -> shift +127/128 -> threshold < 0 -> lit even at 0 diffuse.
    assert_eq!(r.mix_biased(0.0, Ramp::bias_from_byte(255)), 1.0);
    // When bias is None, per-vertex bias is ignored.
    let plain = Ramp {
        bias: RampBias::None,
        ..r
    };
    assert_eq!(plain.mix_biased(1.0, -1.0), 1.0);
}

#[test]
fn ramp_shade_blends_between_color_times_shade_and_color() {
    let r = Ramp {
        shade: Color::rgb(255, 128, 0),
        at: 0.5,
        soft: 0.1,
        bias: RampBias::None,
    };
    let base = [0.8, 0.6, 0.4];
    // Fully lit: base unchanged.
    let lit = r.shade(base, 0.9);
    for i in 0..3 {
        near(lit[i], base[i]);
    }
    // Fully shaded: base * shade.
    let dark = r.shade(base, 0.1);
    near(dark[0], base[0] * 1.0);
    near(dark[1], base[1] * (128.0 / 255.0));
    near(dark[2], 0.0);
    // Midpoint: half way between dark and lit.
    let mid = r.shade(base, 0.5);
    for i in 0..3 {
        near(mid[i], 0.5 * (dark[i] + lit[i]));
    }
    // Linear shade decodes `shade` (128/255 ≈ 0.2159 in linear, not 0.502).
    let dark_lin = r.shade_linear(base, 0.1, 0.0);
    assert!(dark_lin[1] < dark[1], "linear dark is deeper than encoded");
}

#[test]
fn hull_outline_scales_with_height_clamps_near_far_and_respects_zero_vertex_width() {
    let o = HullOutline {
        color: Color::rgb(42, 28, 32),
        px: 1.5,
        width: OutlineWidth::Vertex,
        min_px: 0.75,
        max_px: 4.0,
    };
    // Exact 0 when vertex width is 0 (eyes & mouth), never floored to min_px.
    assert_eq!(o.px_at(4.0, 1080.0, 0.0), 0.0);
    assert_eq!(
        o.offset(
            Vec3::new(1.0, 0.0, 0.0),
            4.0,
            Vec2::new(1920.0, 1080.0),
            0.0
        ),
        Vec2::ZERO
    );
    // At 1080p, 4 m, full vertex width: exactly px = 1.5.
    near(o.px_at(4.0, 1080.0, 1.0), 1.5);
    // At 2160p (4K): doubles to 3.0 px (same visual width).
    near(o.px_at(4.0, 2160.0, 1.0), 3.0);
    // Near ceiling prevents close-up bloat.
    near(o.px_at(0.05, 1080.0, 1.0), 4.0);
    // Far / low-res floor prevents sub-pixel shimmer.
    near(o.px_at(20.0, 240.0, 1.0), 0.75);
    // Variation across 2 m..=20 m at 1080p is well under 25 %.
    let w2 = o.px_at(2.0, 1080.0, 1.0);
    let w20 = o.px_at(20.0, 1080.0, 1.0);
    let spread = (w2 - w20).abs() / w2.min(w20);
    assert!(spread < 0.25, "2m={w2}, 20m={w20}, spread={spread}");
    // Clip offset along +X moves silhouette by `px_at` screen pixels.
    let screen = Vec2::new(1920.0, 1080.0);
    let d = o.offset(Vec3::new(1.0, 0.0, 0.0), 4.0, screen, 1.0);
    let screen_dx = (d.x / 4.0) * (screen.x * 0.5);
    near(screen_dx, 1.5);
    assert_eq!(d.y, 0.0);
}

#[test]
fn toon_surface_packs_unpacks_and_interns() {
    let s = ToonSurface {
        ramp: Some(Ramp {
            shade: Color::rgb(185, 138, 143),
            at: 0.45,
            soft: 0.03,
            bias: RampBias::Vertex,
        }),
        outline: Some(HullOutline {
            color: Color::rgb(42, 28, 32),
            px: 1.5,
            width: OutlineWidth::Vertex,
            min_px: 0.75,
            max_px: 4.0,
        }),
    };
    let packed = s.pack();
    assert_eq!(packed.len(), TOON_BYTES);
    assert_eq!(ToonSurface::unpack(&packed), s);
    assert_eq!(ToonSurface::NONE.pack()[0], 0);
    assert_eq!(
        ToonSurface::unpack(&ToonSurface::NONE.pack()),
        ToonSurface::NONE
    );

    // Every random byte pattern unpacks to finite, valid values.
    for seed in 0..64u32 {
        let mut x = seed.wrapping_mul(0x9E37_79B9) | 1;
        let b: [u8; TOON_BYTES] = core::array::from_fn(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        });
        let u = ToonSurface::unpack(&b);
        if let Some(r) = u.ramp {
            assert!((0.0..=1.0).contains(&r.at));
            assert!((0.0..=1.0).contains(&r.soft));
        }
        if let Some(o) = u.outline {
            assert!(o.px.is_finite() && o.min_px >= 0.0 && o.max_px >= o.min_px);
        }
    }
}

#[test]
fn toon_surface_over_uses_renderer_interning_or_keeps_plain_on_consoles() {
    struct Mock(bool);
    impl Renderer for Mock {
        fn caps(&self) -> &Caps {
            if self.0 { &Caps::PC } else { &Caps::N64 }
        }
        fn begin_frame(&mut self, _: Color) {}
        fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &trino_core::SpriteParams) {}
        fn draw_model(
            &mut self,
            _: ModelId,
            _: &Transform3,
            _: trino_core::Material,
            _: &ModelParams,
        ) {
        }
        fn end_frame(&mut self) {}
        fn toon(&mut self, s: &ToonSurface) -> LayersId {
            if self.0 && !s.is_empty() {
                LayersId::of_toon(7)
            } else {
                LayersId::NONE
            }
        }
    }
    let s = ToonSurface::with_ramp(Ramp::DEFAULT);
    let base = ModelParams::tinted(Color::rgb(200, 150, 120));
    assert_eq!(s.over(&mut Mock(false), &base), base);
    let on = s.over(&mut Mock(true), &base);
    assert_eq!(on.layers.toon(), Some(7));
    assert_eq!(on.tint, base.tint);
}

#[test]
fn scene_node_distinguishes_toon_liquid_and_submesh_blocks() {
    static TOON: ToonSurface = ToonSurface {
        ramp: Some(Ramp::DEFAULT),
        outline: Some(HullOutline::DEFAULT),
    };
    static TOON_BLK: [u8; trino_core::scene::NODE_SURFACES_BYTES] = node_toon(&TOON, None);
    static LIQ_BLK: [u8; trino_core::scene::NODE_SURFACES_BYTES] =
        node_liquid(&LiquidSurface::new(Liquid::DEFAULT));
    static SUB_BLK: [u8; trino_core::scene::NODE_SURFACES_BYTES] =
        node_surfaces(&[SubmeshSurface::of(&ModelParams::DEFAULT)]);
    let mk = |surfaces| SceneNode {
        name: "n",
        tags: trino_core::Tags::List(&[]),
        matrix: trino_core::Mat34::IDENTITY,
        model: None,
        params: ModelParams::DEFAULT,
        anim: None,
        collider: None,
        lod: trino_core::Lods::NONE,
        sound: None,
        cell: trino_core::NO_CELL,
        vis: None,
        glow: None,
        character: None,
        access: None,
        surfaces,
        light: 0,
        mask: None,
    };
    let t = mk(Some(&TOON_BLK));
    assert_eq!(t.toon(), Some(TOON.quantized()));
    assert!(t.liquid().is_none());
    assert!(t.submesh_surfaces().is_none());
    assert!(mk(Some(&LIQ_BLK)).toon().is_none());
    assert!(mk(Some(&SUB_BLK)).toon().is_none());
    assert!(mk(None).toon().is_none());
}

/// Build a 1-triangle TMDL blob with an optional custom `TOON` section body.
fn tri_tmdl(toon_body: Option<&[u8]>) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(TMDL_MAGIC);
    b.extend_from_slice(&3u32.to_le_bytes()); // 3 verts
    b.extend_from_slice(&3u32.to_le_bytes()); // 3 indices
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for c in p {
            b.extend_from_slice(&c.to_le_bytes());
        }
    }
    for _ in 0..3 {
        for c in [0.0f32, 0.0, -1.0] {
            b.extend_from_slice(&c.to_le_bytes());
        }
    }
    for _ in 0..3 {
        b.extend_from_slice(&[255, 255, 255, 255]);
    }
    for i in [0u16, 1, 2] {
        b.extend_from_slice(&i.to_le_bytes());
    }
    if let Some(body) = toon_body {
        b.extend_from_slice(b"TOON");
        b.extend_from_slice(&(body.len() as u32).to_le_bytes());
        b.extend_from_slice(body);
    }
    b
}

#[test]
fn tmdl_toon_section_parses_attrs_and_smooth_normals_and_rejects_bad_data() {
    // Without TOON: defaults (128 bias, 255 width, mesh normal).
    let plain = tri_tmdl(None);
    let m = Mesh::from_tmdl(&plain).unwrap();
    assert!(!m.has_toon() && !m.has_toon_normals());
    assert_eq!((m.ramp_bias_byte(0), m.line_width_byte(0)), (128, 255));
    assert_eq!(m.outline_normal(0), Vec3::new(0.0, 0.0, -1.0));

    // With attrs only (flags = 0).
    let mut body = 0u32.to_le_bytes().to_vec();
    body.extend_from_slice(&[0, 255, 128, 0, 255, 128]);
    let blob = tri_tmdl(Some(&body));
    let m = Mesh::from_tmdl(&blob).unwrap();
    assert!(m.has_toon() && !m.has_toon_normals());
    assert_eq!((m.ramp_bias_byte(0), m.line_width_byte(0)), (0, 255));
    assert_eq!((m.ramp_bias_byte(1), m.line_width_byte(1)), (128, 0));
    assert_eq!((m.ramp_bias_byte(2), m.line_width_byte(2)), (255, 128));
    // Layout round-trip keeps the TOON spans.
    let layout = m.layout(&blob);
    let m2 = Mesh::from_layout(&blob, &layout);
    assert_eq!((m2.ramp_bias_byte(1), m2.line_width_byte(1)), (128, 0));

    // With smooth normals (flags = TOON_FLAG_NORMALS).
    let n0 = Vec3::new(1.0, 0.0, 0.0);
    let n1 = Vec3::new(0.0, 1.0, 0.0);
    let n2 = Vec3::new(0.6, 0.8, 0.0);
    let mut body_n = TOON_FLAG_NORMALS.to_le_bytes().to_vec();
    body_n.extend_from_slice(&[128, 255, 128, 255, 128, 255]);
    for n in [n0, n1, n2] {
        let e = encode_smooth_normal(n);
        body_n.extend_from_slice(&[e[0] as u8, e[1] as u8, e[2] as u8]);
    }
    let blob_n = tri_tmdl(Some(&body_n));
    let mn = Mesh::from_tmdl(&blob_n).unwrap();
    assert!(mn.has_toon() && mn.has_toon_normals());
    for (i, want) in [n0, n1, n2].into_iter().enumerate() {
        let got = mn.outline_normal(i);
        assert!(
            (got - want).dot(got - want) < 1e-3,
            "{i}: {got:?} != {want:?}"
        );
    }
    assert_eq!(decode_smooth_normal([0, 0, 0], n1), n1);

    // Malformed sections are rejected cleanly.
    assert_eq!(
        Mesh::from_tmdl(&tri_tmdl(Some(&[0, 0]))).unwrap_err(),
        MeshError::BadSection
    );
    // Unknown flag bit.
    assert_eq!(
        Mesh::from_tmdl(&tri_tmdl(Some(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0]))).unwrap_err(),
        MeshError::BadSection
    );
    // Truncated attrs.
    assert_eq!(
        Mesh::from_tmdl(&tri_tmdl(Some(&[0, 0, 0, 0, 128, 255]))).unwrap_err(),
        MeshError::BadSection
    );
    // Truncated smooth normals.
    assert_eq!(
        Mesh::from_tmdl(&tri_tmdl(Some(&[
            1, 0, 0, 0, 128, 255, 128, 255, 128, 255, 0, 0
        ])))
        .unwrap_err(),
        MeshError::BadSection
    );
}
