//! A renderer that goes on for one whose device was lost (issue #287, ADR
//! 0091; `renderer/take_over.rs`): what the game and the host told the first
//! one once, before the loss, still holds. The field list is checked by the
//! compiler (it names every field of `PcRenderer`); this checks what the list
//! is worth. GPU-gated like the goldens.

use trino_core::quality::{QualityPreset, QualitySettings};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Color, CvdMode, DEFAULT_LIGHT, DynVertex, DynamicMesh, HwTier, Insets, LayerBlend, LayersId,
    Liquid, LiquidSurface, Mat34, Material, ModelId, ModelParams, PrecompileRequest, Renderer,
    ScenePrecision, Screen, SpriteId, SurfaceLayer, SurfaceLayers, TexFilter, TextureImage,
    TextureWrite, Vec2, Vec3,
};
use trino_platform_pc::renderer::{AoView, MemoryPolicy, PostView, ShadowView, StereoView};
use trino_platform_pc::{PcRenderer, SimProfile};

const FLOOR: ModelId = ModelId(3);
const HIGH: ModelId = ModelId(4);
const CHECKS: SpriteId = SpriteId(9);
const MASK: SpriteId = SpriteId(10);
const DIRT: SpriteId = SpriteId(11);
const CANVAS: SpriteId = SpriteId(12);

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(r) => Some(r),
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn plate(size: f32, y: f32) -> Vec<u8> {
    let at = |x: f32, z: f32| {
        let up = Vec3::new(0.0, 1.0, 0.0);
        DynVertex {
            uv: Vec2::new(x * 2.0, z * 2.0),
            ..DynVertex::new(Vec3::new(x * size, y, z * size), up, Color::WHITE)
        }
    };
    let v = [at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)];
    let mesh = DynamicMesh::new(&v, &[0, 2, 1, 0, 3, 2]).textured(CHECKS);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

/// The textures, which the host loads again on the new device.
fn textures(r: &mut PcRenderer) {
    let of =
        |f: fn(u32, u32) -> [u8; 4]| -> Vec<u8> { (0..64).flat_map(|i| f(i % 8, i / 8)).collect() };
    let checks = of(|x, y| {
        if (x + y) % 2 == 0 {
            [250, 220, 180, 255]
        } else {
            [60, 90, 40, 255]
        }
    });
    let mask = of(|x, y| [(x * 36) as u8, (y * 36) as u8, 90, 255]);
    let dirt = of(|x, _| [120, 80, (x * 30) as u8, 255]);
    r.upload_sprite(CHECKS, 8, 8, &checks);
    r.upload_sprite(MASK, 8, 8, &mask);
    r.upload_sprite(DIRT, 8, 8, &dirt);
}

/// What a game holds from its start on.
#[derive(Clone, Copy, Debug)]
struct Ids {
    layers: LayersId,
    liquid: LayersId,
}

fn start(r: &mut PcRenderer) -> Ids {
    r.set_camera(&Camera3 {
        eye: Vec3::new(1.0, 2.6, -5.0),
        target: Vec3::new(0.3, 0.2, 0.0),
        fov_y: 50f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&Light {
        color: Color::rgb(255, 210, 150),
        ..DEFAULT_LIGHT
    });
    r.set_texture_filter(TexFilter::Bilinear);
    assert_eq!(r.set_dynamic_mesh_limit(700), 700);
    // (The second of each: a table that starts over has no second.)
    let layer = |blend| SurfaceLayers::new(MASK, 4.0).with(0, SurfaceLayer::new(DIRT, 1.5, blend));
    r.surface_layers(&layer(LayerBlend::Multiply));
    let layers = r.surface_layers(&layer(LayerBlend::Overlay));
    let liquid = |mid| Liquid {
        mask: MASK,
        mid,
        ..Liquid::DEFAULT
    };
    LiquidSurface::new(liquid(Color::rgb(20, 40, 200))).over(r, &ModelParams::DEFAULT);
    let liquid = LiquidSurface::new(liquid(Color::rgb(200, 60, 20)))
        .over(r, &ModelParams::DEFAULT)
        .layers;
    assert!(layers != LayersId::NONE && liquid != LayersId::NONE);
    Ids { layers, liquid }
}

/// A frame of a game that says nothing twice.
fn frame(r: &mut PcRenderer, ids: Ids) -> Vec<u8> {
    r.begin_frame(Color::rgb(30, 40, 60));
    let v = Material::VertexLit;
    let of = |texture, layers| ModelParams {
        texture,
        layers,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, v, &of(Some(CHECKS), ids.layers));
    r.draw_model_matrix(HIGH, &Mat34::IDENTITY, v, &of(None, ids.liquid));
    r.end_frame();
    r.read_offscreen()
}

#[test]
fn the_game_goes_on_with_what_it_said_once() {
    let _g = gpu();
    let (Some(mut old), Some(mut new)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    old.set_internal_size(320, 180);
    textures(&mut old);
    old.upload_mesh(FLOOR, plate(3.0, 0.0));
    old.upload_mesh(HIGH, plate(0.8, 0.7));
    let ids = start(&mut old);
    let want = frame(&mut old, ids);
    // Each of them is in the picture.
    let none = LayersId::NONE;
    for without in [
        Ids {
            layers: none,
            ..ids
        },
        Ids {
            liquid: none,
            ..ids
        },
    ] {
        assert!(want != frame(&mut old, without), "{without:?}");
    }
    let image = TextureImage {
        width: 2,
        height: 2,
        rgba: &[200; 16],
    };
    assert_eq!(
        old.write_texture(CANVAS, &image, 7),
        Ok(TextureWrite::Uploaded)
    );
    old.lose_device();

    new.take_over(old);
    new.set_internal_size(320, 180);
    textures(&mut new);
    // (No mesh uploaded, no camera, no light, no filter, no table.)
    assert!(want == frame(&mut new, ids), "another picture");
    assert_eq!(new.set_dynamic_mesh_limit(700), 700);
    // Its own texture: not held, so the game that asks writes it again.
    assert_eq!(new.texture_version(CANVAS), None);
    assert_eq!(
        new.write_texture(CANVAS, &image, 7),
        Ok(TextureWrite::Uploaded)
    );
}

#[test]
fn the_limit_of_dynamic_meshes_comes_along() {
    let _g = gpu();
    let (Some(mut old), Some(mut new)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    old.set_dynamic_mesh_limit(300);
    new.take_over(old);
    let v = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]].map(|[x, y]| {
        DynVertex::new(
            Vec3::new(x, y, 0.0),
            Vec3::new(0.0, 0.0, -1.0),
            Color::WHITE,
        )
    });
    let mesh = DynamicMesh::new(&v, &[0, 1, 2]);
    new.begin_frame(Color::BLACK);
    for _ in 0..301 {
        new.draw_mesh(&mesh, &Mat34::IDENTITY, &ModelParams::DEFAULT);
    }
    new.end_frame();
    assert_eq!(new.dropped_meshes().len(), 1, "300 of 301 drawn");
}

/// Everything a host, a tool or the player's options set, each to something
/// it is not by default.
#[test]
fn the_hosts_and_the_players_settings_come_along() {
    let _g = gpu();
    let (Some(mut old), Some(mut new)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    let quality = QualitySettings {
        render_scale: 0.7,
        anisotropy: 4,
        lod_bias: 0.5,
        ..QualitySettings::HIGH
    };
    assert_ne!(quality, QualitySettings::default());
    let policy = MemoryPolicy {
        idle_targets: Some(77),
        release_meshes: Some(5),
        ..MemoryPolicy::SAVE
    };
    let insets = Insets {
        left: 3,
        top: 5,
        right: 7,
        bottom: 9,
    };
    old.set_refresh_hz(144);
    old.apply_quality(&quality);
    old.set_memory_policy(policy);
    old.set_memory_fit(0.75, 0.5);
    old.set_strict(true);
    old.set_cvd_view(CvdMode::Tritanopia);
    old.set_cvd_filter(CvdMode::Deuteranopia);
    old.set_post_view(PostView::Off);
    old.set_ao_view(AoView::Off);
    old.set_shadow_view(ShadowView::Off);
    old.set_mipmaps(false);
    old.set_hw_tnl(false);
    // (The defaults follow the machine's cores.)
    old.set_tnl_threads(if new.tnl_threads() == 2 { 3 } else { 2 });
    old.set_precompile_threads(if new.precompile_threads() == 2 { 3 } else { 2 });
    old.set_safe_area(Some(insets));
    old.set_stereo_slider(0.25);
    old.set_vi_dedither(false);
    old.set_draw_report(true);
    old.name_model(FLOOR, "models/floor");
    old.set_bc(false);
    old.upload_mesh(FLOOR, plate(3.0, 0.0));
    old.begin_frame(Color::BLACK);
    old.draw_model_matrix(
        FLOOR,
        &Mat34::IDENTITY,
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    old.end_frame();
    let of = |r: &PcRenderer| {
        [
            format!("{:?} {} {}", r.quality(), r.refresh_hz(), r.render_scale()),
            format!("{} {}", r.msaa(), r.lod_bias()),
            format!("{:?} {}", r.memory_policy(), r.memory_fit()),
            format!("{:?} {:?}", r.cvd_view(), r.cvd_filter()),
            format!(
                "{:?} {:?} {:?}",
                r.post_view(),
                r.ao_view(),
                r.shadow_view()
            ),
            format!("{} {}", r.samples_mipmaps(), r.hw_tnl()),
            format!("{} {}", r.tnl_threads(), r.precompile_threads()),
            format!("{:?} {}", r.safe_area(Screen::Top), r.stereo_slider()),
            format!("{}", r.vi_dedither()),
            format!("{:?}", r.draw_report_lines(4)),
            format!("{:?}", r.stats()),
            format!("{:?}", r.video_memory_peak()),
            format!(
                "{}",
                r.supports_compressed(trino_platform_pc::CompressedFormat::Bc7)
            ),
        ]
    };
    let fresh = of(&new);
    let want = of(&old);
    for (f, w) in fresh.iter().zip(&want) {
        assert_ne!(f, w, "set to what it is anyway");
    }
    new.take_over(old);
    assert_eq!(of(&new), want);
}

/// Antialiasing a host chose apart from the preset stays as it chose, on or
/// off, and the preset still says its own.
#[test]
fn msaa_chosen_after_the_preset_comes_along() {
    let _g = gpu();
    for (preset, chosen) in [(4, false), (1, true)] {
        let (Some(mut old), Some(mut new)) =
            (headless(SimProfile::Native), headless(SimProfile::Native))
        else {
            return;
        };
        old.apply_quality(&QualitySettings {
            msaa: preset,
            ..QualitySettings::HIGH
        });
        let of_the_preset = old.msaa();
        old.set_msaa(chosen);
        let want = (old.msaa(), old.quality());
        assert_ne!(want.0, of_the_preset, "chosen as the preset has it");
        new.take_over(old);
        assert_eq!((new.msaa(), new.quality()), want);
    }
}

/// A console's profile has settings of its own.
#[test]
fn a_consoles_tier_and_views_come_along() {
    let _g = gpu();
    let (Some(mut old), Some(mut new)) = (headless(SimProfile::N3ds), headless(SimProfile::N3ds))
    else {
        return;
    };
    old.set_hw_tier(HwTier::Expanded);
    old.set_stereo_view(StereoView::Anaglyph);
    let of = |r: &PcRenderer| (r.hw_tier(), r.stereo_view());
    let want = of(&old);
    assert_eq!(want, (HwTier::Expanded, StereoView::Anaglyph));
    assert!(of(&new).0 != want.0 && of(&new).1 != want.1);
    new.take_over(old);
    assert_eq!(of(&new), want);
}

/// Dynamic resolution goes on from the scale it had got to.
#[test]
fn dynamic_resolution_goes_on_where_it_was() {
    let _g = gpu();
    let (Some(mut old), Some(mut new)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    let q = trino_core::PresetTable::BUILT_IN.get(QualityPreset::High);
    let q = QualitySettings {
        dynamic_resolution: Some(trino_core::DynRes {
            min_scale: 0.5,
            max_scale: 1.0,
            ..Default::default()
        }),
        ..q
    };
    old.apply_quality(&q);
    old.set_render_scale(0.6);
    new.take_over(old);
    assert_eq!(new.render_scale(), 0.6);
    assert_eq!(new.quality(), Some(q));
    assert!(new.scene_apart());
}

/// What the game asked to have built is built for the new device too, for the
/// precision it asked for, and nothing it did not ask for.
#[test]
fn what_was_asked_to_be_built_is_built_again() {
    let _g = gpu();
    let (Some(mut old), Some(mut new), Some(mut other)) = (
        headless(SimProfile::Native),
        headless(SimProfile::Native),
        headless(SimProfile::Native),
    ) else {
        return;
    };
    let (bits32, bits64) = (ScenePrecision::Bits32, ScenePrecision::Bits64);
    old.precompile(&PrecompileRequest::EVERYTHING.with_precision(bits32));
    new.take_over(old);
    let t = std::time::Instant::now();
    while !new.precompile_status().is_done() {
        assert!(t.elapsed().as_secs() < 120, "{:?}", new.precompile_status());
        new.begin_frame(Color::BLACK);
        new.end_frame();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!new.float_passes(bits32).is_empty(), "nothing built");
    assert!(new.float_passes(bits64).is_empty(), "the other precision's");
    // Who asked for nothing gets nothing, and a second heir gets the same.
    let Some(idle) = headless(SimProfile::Native) else {
        return;
    };
    other.take_over(idle);
    assert_eq!(other.precompile_status().total, 0);
    other.take_over(new);
    assert!(other.precompile_status().total > 0);
}
