//! `castle64::selftest::engine_checks` on the PC backend — the same checks
//! the N64/3DS self-tests run inside ares/Azahar. GPU-gated like the
//! goldens (`TRINO_REQUIRE_GPU=1` turns a missing adapter into a failure).

use std::path::PathBuf;

use trino_platform_pc::{PcPlatform, PcRenderer, SimProfile};

#[path = "support/engine_assets.rs"]
mod support;
use support::engine_assets;

/// A strict PC renderer with every baked asset, and a platform serving the
/// blobs and a save file. `None` (skip) without a GPU.
fn pc_target(profile: SimProfile, save_dir: &std::path::Path) -> Option<(PcRenderer, PcPlatform)> {
    pc_target_on(profile, trino_core::HwTier::Base, save_dir)
}

/// [`pc_target`] simulating a console's hardware tier (`TRINO_SIM=n64x`,
/// `3dsnew`; issue #54).
fn pc_target_on(
    profile: SimProfile,
    tier: trino_core::HwTier,
    save_dir: &std::path::Path,
) -> Option<(PcRenderer, PcPlatform)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let baked = engine_assets(&root, trino_asset_pipeline::Platform::Pc);
    let assets = trino_asset_pipeline::load_dir(baked, None).unwrap();
    let mut renderer = match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return None;
        }
    };
    renderer.set_strict(true);
    renderer.set_hw_tier(tier);
    let mut platform = PcPlatform::new(&profile.caps().with_tier(tier))
        .with_save_file(save_dir.join("selftest.sav"));
    // The 3DS profile samples each sprite's 3DS format, like Azahar.
    let target = match profile {
        SimProfile::N3ds => trino_asset_pipeline::Platform::N3ds,
        _ => trino_asset_pipeline::Platform::Pc,
    };
    for s in assets.sprites {
        let px = s.pixels_for(target);
        let id = trino_core::SpriteId(s.id);
        // A mipmapped sprite goes up with its chain, as the PC runner does
        // (the console profiles sample its level 0 anyway).
        if s.mipmaps {
            renderer.upload_sprite_mipmapped_with(id, s.width, s.height, px, s.mip_alpha);
        } else {
            renderer.upload_sprite(id, s.width, s.height, px);
        }
    }
    for f in assets.fonts {
        renderer.upload_font(trino_core::FontId(f.id), f.table);
    }
    // The console profiles draw what the consoles' bake grades (issue #64), and
    // get only the models that bake holds: a PC model of more joints than the
    // console takes has its variant there (`platforms`, issue #387).
    let manifest =
        trino_asset_pipeline::Manifest::load(&root.join("assets/manifest.toml")).unwrap();
    let console = match profile {
        SimProfile::N64 => Some(trino_asset_pipeline::Platform::N64),
        SimProfile::N3ds => Some(trino_asset_pipeline::Platform::N3ds),
        _ => None,
    };
    let baked_there = |logical: &str| {
        let entry = logical
            .strip_prefix("models/")
            .and_then(|n| manifest.models.get(n));
        console.is_none_or(|c| entry.is_none_or(|e| e.bakes_for(c)))
    };
    for m in assets.models {
        if !baked_there(&m.logical) {
            continue;
        }
        let tmdl = match (profile, m.graded) {
            (SimProfile::N64 | SimProfile::N3ds, Some(g)) => g,
            _ => m.tmdl,
        };
        renderer.upload_mesh(trino_core::ModelId(m.id), tmdl);
    }
    for b in assets.blobs {
        renderer.take_lut_blob(b.id, &b.bytes);
        platform.insert_blob(trino_core::BlobId(b.id), b.bytes);
    }
    Some((renderer, platform))
}

/// Every check on the N64 profile (one screen: `dual_screen` collapses).
#[test]
fn engine_checks_pass_on_pc() {
    let save_dir = tempfile::tempdir().unwrap();
    let Some((mut renderer, mut platform)) = pc_target(SimProfile::N64, save_dir.path()) else {
        return;
    };
    castle64::selftest::engine_checks(&mut renderer, &mut platform).unwrap();
    assert_eq!(
        castle64::selftest::dual_screen(&mut renderer),
        Ok(false),
        "single screen"
    );
    assert_eq!(
        castle64::selftest::ui_layout(&mut renderer, &mut platform),
        Ok(true),
        "the UI probed on one screen (the touch button on the main one)"
    );
}

/// Every check on the 3DS profile, whose simulated second screen the
/// `dual_screen` step probes (3D and 2D on both screens, read back).
#[test]
fn engine_checks_pass_on_the_pc_3ds_profile() {
    let save_dir = tempfile::tempdir().unwrap();
    let Some((mut renderer, mut platform)) = pc_target(SimProfile::N3ds, save_dir.path()) else {
        return;
    };
    castle64::selftest::engine_checks(&mut renderer, &mut platform).unwrap();
    assert_eq!(
        castle64::selftest::dual_screen(&mut renderer),
        Ok(true),
        "both screens probed"
    );
    assert_eq!(
        castle64::selftest::ui_layout(&mut renderer, &mut platform),
        Ok(true),
        "the UI probed on both screens (a tap on the touch screen)"
    );
}

/// Every check on the simulated expanded tiers (issue #54): the N64 with
/// the Expansion Pak and the New 3DS. The `hw tier` step sees the tier's
/// caps and, the PC's one bake serving every tier, the base tier's data.
#[test]
fn engine_checks_pass_on_the_simulated_expanded_tiers() {
    use castle64::selftest::{TierReport, hw_tier};
    use trino_core::HwTier;
    let save_dir = tempfile::tempdir().unwrap();
    for (key, ram, cores, base_ram) in [
        ("n64x", 8u32 << 20, 1, 4u32 << 20),
        ("3dsnew", 64 << 20, 2, 64 << 20),
    ] {
        let (profile, tier) = SimProfile::parse_tier(key).unwrap();
        assert_eq!(tier, HwTier::Expanded);
        let Some((mut renderer, mut platform)) = pc_target_on(profile, tier, save_dir.path())
        else {
            return;
        };
        castle64::selftest::engine_checks(&mut renderer, &mut platform).unwrap();
        assert_eq!(
            hw_tier(&mut renderer, &mut platform),
            Ok(TierReport {
                tier: HwTier::Expanded,
                data: HwTier::Base,
                ram_bytes: ram,
                cpu_cores: cores,
                sparks: 4,
            }),
            "{key}"
        );
        // The base tier of the same profile, for contrast.
        let Some((mut renderer, mut platform)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let base = hw_tier(&mut renderer, &mut platform).unwrap();
        assert_eq!(
            (base.tier, base.ram_bytes),
            (HwTier::Base, base_ram),
            "{key}"
        );
        // A platform claiming a tier its renderer does not simulate fails.
        platform.set_hw_tier(HwTier::Expanded);
        assert!(hw_tier(&mut renderer, &mut platform).is_err(), "{key}");
    }
}

/// The `shader precompile` step (issue #101) on the PC's profiles: each
/// warms its lazy passes on workers while frames keep coming (the console
/// profiles still draw with wgpu pipelines: shadows, color-vision views),
/// and a second request finds nothing. The real N64 and 3DS answer 0
/// passes (their shaders are assembled at build time) in ares and Azahar.
#[test]
fn the_shader_precompile_step_warms_the_pc_and_skips_the_consoles() {
    use castle64::selftest::shader_precompile;
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, mut platform)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let r = shader_precompile(&mut renderer, &mut platform).unwrap();
        // The PC's console profiles still draw with wgpu pipelines (their
        // shadow and color-vision passes): they warm too, just fewer.
        assert!(r.passes > 0, "{profile:?}: {r:?}");
        assert!(r.threads >= 1, "{profile:?}: {r:?}");
    }
}

/// The `foliage` step (issue #374): the native profile also leans the cards
/// in the wind, which the console looks have no tier for.
#[test]
fn the_foliage_step_draws_and_sways_on_the_native_profile() {
    use trino_core::Renderer as _;
    let save_dir = tempfile::tempdir().unwrap();
    for gpu in [true, false] {
        let Some((mut renderer, _)) = pc_target(SimProfile::Native, save_dir.path()) else {
            return;
        };
        assert!(renderer.caps().wind_sway);
        renderer.set_hw_tnl(gpu);
        assert_eq!(
            castle64::selftest::foliage(&mut renderer),
            Ok(true),
            "GPU path {gpu}"
        );
    }
}

/// The `dynamic mesh` step on the PC's profiles: the native one draws the
/// two quads and the rewrite on both T&L paths; the console profiles take
/// none.
#[test]
fn the_dynamic_mesh_step_draws_on_the_native_profile_only() {
    use castle64::selftest::{DynamicProbe, dynamic_mesh};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        if profile != SimProfile::Native {
            assert_eq!(dynamic_mesh(&mut renderer), Ok(DynamicProbe::NoneHere));
            continue;
        }
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(
                dynamic_mesh(&mut renderer),
                Ok(DynamicProbe::Probed),
                "GPU path {gpu}"
            );
        }
    }
}

/// The `linear light` step: the native profile shows the core's color on
/// both T&L paths; the console profiles have no such tier.
#[test]
fn the_linear_light_step_probes_the_native_profile_only() {
    use castle64::selftest::{DynamicProbe, linear_light};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let want = if profile == SimProfile::Native {
            DynamicProbe::Probed
        } else {
            DynamicProbe::NoneHere
        };
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(linear_light(&mut renderer), Ok(want), "GPU path {gpu}");
        }
    }
}

/// The `lamp shadow` step: the native profile blocks a marked lamp on both
/// T&L paths; the console profiles have no such maps.
#[test]
fn the_lamp_shadow_step_probes_the_native_profile_only() {
    use castle64::selftest::{DynamicProbe, lamp_shadow};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let want = if profile == SimProfile::Native {
            DynamicProbe::Probed
        } else {
            DynamicProbe::NoneHere
        };
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(lamp_shadow(&mut renderer), Ok(want), "GPU path {gpu}");
        }
    }
}

/// The `linear sky` step (issue #299, ADR 0089): the native profile shows
/// what the core works out on both T&L paths, and its picture is the golden;
/// the console profiles have no such tier.
#[test]
fn the_linear_sky_step_probes_the_native_profile_only() {
    use castle64::linear_sky::{linear_sky, linear_sky_frame};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let native = profile == SimProfile::Native;
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(linear_sky(&mut renderer), Ok(native), "GPU path {gpu}");
            if native {
                renderer.set_internal_size(640, 480);
                linear_sky_frame(&mut renderer);
                let (w, h) = renderer.internal_size();
                let img = renderer.read_offscreen();
                let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
                trino_golden::Goldens::new(root, "pc")
                    .check("linear_sky", &(w, h, img))
                    .unwrap_or_else(|e| panic!("GPU path {gpu}: {e}"));
            }
        }
    }
}

/// The `cascades` step (ADR 0135): the native profile shows a shadow near
/// and one far on both T&L paths, under the linear tier too; the console
/// profiles have one map or none.
#[test]
fn the_cascades_step_probes_the_native_profile_only() {
    use castle64::selftest::{DynamicProbe, cascades, cascades_frame, check_cascades};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let want = if profile == SimProfile::Native {
            DynamicProbe::Probed
        } else {
            DynamicProbe::NoneHere
        };
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(cascades(&mut renderer), Ok(want), "GPU path {gpu}");
            if profile == SimProfile::Native {
                for step in castle64::selftest::CASCADES_STEPS {
                    cascades_frame(&mut renderer, true, step);
                }
                let size = renderer.internal_size();
                let read = |x, y| trino_core::Renderer::read_pixel(&mut renderer, x, y);
                assert_eq!(check_cascades(size, read), Ok(true), "linear, GPU {gpu}");
            }
        }
    }
}

/// The `surface maps` step (issue #365, ADR 0121): each cell of its cards
/// shows what the core works out, on both T&L paths and both tiers, and the
/// picture is the golden; the console profiles draw no maps.
#[test]
fn the_surface_maps_step_probes_the_native_profile_only() {
    use castle64::surface_maps::{check_surface_maps, surface_maps, surface_maps_frame};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let native = profile == SimProfile::Native;
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(surface_maps(&mut renderer), Ok(native), "GPU path {gpu}");
            if native {
                renderer.set_internal_size(640, 480);
                surface_maps_frame(&mut renderer).unwrap();
                let (w, h) = renderer.internal_size();
                let img = renderer.read_offscreen();
                let caps = *trino_core::Renderer::caps(&renderer);
                let worst = check_surface_maps(&caps, (w, h), |x, y| {
                    let i = ((y * w + x) * 4) as usize;
                    Some(trino_core::Color::rgb(img[i], img[i + 1], img[i + 2]))
                });
                println!("GPU path {gpu}: {worst:?} of 255 off the core");
                assert!(worst.unwrap().unwrap() <= 2, "GPU path {gpu}: {worst:?}");
                let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
                trino_golden::Goldens::new(root, "pc")
                    .check("surface_maps", &(w, h, img))
                    .unwrap_or_else(|e| panic!("GPU path {gpu}: {e}"));
            }
        }
    }
}

/// The `parallax` step (issue #366, ADR 0122): each probe of its cards shows
/// the cell the core's march says, on both T&L paths, and the picture is the
/// golden; the console profiles draw no parallax.
#[test]
fn the_parallax_step_probes_the_native_profile_only() {
    use castle64::parallax::{
        MARK_MODEL, SHARE_MODEL, check_mark, check_parallax, check_share, mark_frame, mark_model,
        parallax, parallax_frame, share_frame, share_model,
    };
    type Frame = fn(&mut dyn trino_core::Renderer) -> Result<(), &'static str>;
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let native = profile == SimProfile::Native;
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(parallax(&mut renderer), Ok(native), "GPU path {gpu}");
            if native {
                renderer.set_internal_size(640, 480);
                parallax_frame(&mut renderer).unwrap();
                let (w, h) = renderer.internal_size();
                let img = renderer.read_offscreen();
                let caps = *trino_core::Renderer::caps(&renderer);
                let moved = check_parallax(&caps, (w, h), |x, y| {
                    let i = ((y * w + x) * 4) as usize;
                    Some(trino_core::Color::rgb(img[i], img[i + 1], img[i + 2]))
                });
                println!("GPU path {gpu}: {moved:?} probes moved");
                let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
                trino_golden::Goldens::new(root, "pc")
                    .check("parallax", &(w, h, img))
                    .unwrap_or_else(|e| panic!("GPU path {gpu}: {e}"));
                // The same cards, the marched one from a mesh whose strip
                // took all of the march (`RLFW`): read flat.
                renderer.upload_mesh(SHARE_MODEL, share_model());
                for (shared, frame) in [(true, share_frame as Frame), (false, parallax_frame)] {
                    frame(&mut renderer).unwrap();
                    let img = renderer.read_offscreen();
                    let read = |x: u32, y: u32| {
                        let i = ((y * w + x) * 4) as usize;
                        Some(trino_core::Color::rgb(img[i], img[i + 1], img[i + 2]))
                    };
                    let flat = check_share(&caps, (w, h), read);
                    assert_eq!(flat.is_ok(), shared, "GPU path {gpu}: {flat:?}");
                }
                // A mark over the march, drawn and then not.
                renderer.upload_mesh(MARK_MODEL, mark_model());
                for (marked, frame) in [(true, mark_frame as Frame), (false, parallax_frame)] {
                    frame(&mut renderer).unwrap();
                    let img = renderer.read_offscreen();
                    let moved = check_mark(&caps, (w, h), |x, y| {
                        let i = ((y * w + x) * 4) as usize;
                        Some(trino_core::Color::rgb(img[i], img[i + 1], img[i + 2]))
                    });
                    assert_eq!(moved.is_ok(), marked, "GPU path {gpu}: {moved:?}");
                }
            }
        }
    }
}

/// The `linear blend` step: the native profile shows the numbers worked out
/// by hand on both T&L paths; the console profiles have no such tier.
#[test]
fn the_linear_blend_step_probes_the_native_profile_only() {
    use castle64::selftest::{DynamicProbe, linear_blend};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let want = if profile == SimProfile::Native {
            DynamicProbe::Probed
        } else {
            DynamicProbe::NoneHere
        };
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(linear_blend(&mut renderer), Ok(want), "GPU path {gpu}");
        }
    }
}

/// The `any scale`, `draw order`, `draw modes` and `runtime textures` steps
/// (issue #222), `kept meshes` (ADR 0095) and `level fade` (ADR 0132): their pixels are read on the native profile, on both T&L paths. The console
/// profiles, which `engine_checks` runs on, ignore what they draw with.
#[test]
fn the_steps_of_the_native_draws_probe_the_native_profile_only() {
    use castle64::selftest::{
        any_scale, draw_modes, draw_order, kept_meshes, level_fade, runtime_textures, toon,
    };
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let want = Ok(profile == SimProfile::Native);
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            let what = format!("{profile:?}, GPU path {gpu}");
            assert_eq!(any_scale(&mut renderer), want, "any scale, {what}");
            assert_eq!(draw_order(&mut renderer), want, "draw order, {what}");
            assert_eq!(draw_modes(&mut renderer), want, "draw modes, {what}");
            assert_eq!(level_fade(&mut renderer), want, "level fade, {what}");
            assert_eq!(runtime_textures(&mut renderer), want, "textures, {what}");
            assert_eq!(kept_meshes(&mut renderer), want, "kept meshes, {what}");
            assert_eq!(toon(&mut renderer), want, "toon, {what}");
        }
    }
}

/// The `ribbon` step (issue #192) on the PC's profiles: every profile writes
/// the same strands (the same hash), and the writer takes them where the
/// profile draws dynamic meshes (the native one) and refuses them where it
/// draws none (the console profiles).
#[test]
fn the_ribbon_step_writes_the_same_strands_and_keeps_to_the_profiles_caps() {
    use castle64::selftest::{RIBBON_HASH, RIBBON_VERTICES, ribbon};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let r = ribbon(&renderer).unwrap_or_else(|e| panic!("{profile:?}: {e}"));
        assert_eq!(
            (r.hash, r.vertices, r.drawable),
            (RIBBON_HASH, RIBBON_VERTICES, profile == SimProfile::Native),
            "{profile:?}"
        );
    }
}

/// The `helpers and springs` step (issues #396, #399, ADR 0114) on every PC
/// profile: every profile reproduces the pinned hashes and reports its tier's
/// `Caps::max_spring_chains`.
#[test]
fn the_helpers_and_springs_step_matches_the_pinned_hashes_on_every_profile() {
    use castle64::selftest::{HELPERS_HASH, SPRINGS_HASH, helpers_and_springs};
    let save_dir = tempfile::tempdir().unwrap();
    for (profile, chains) in [
        (SimProfile::Native, 16u8),
        (SimProfile::N3ds, 2),
        (SimProfile::N64, 0),
    ] {
        let Some((renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let r = helpers_and_springs(&renderer).unwrap_or_else(|e| panic!("{profile:?}: {e}"));
        assert_eq!(
            (r.helpers, r.springs, r.max_chains),
            (HELPERS_HASH, SPRINGS_HASH, chains),
            "{profile:?}"
        );
    }
}

/// The `faces` step (issue #397) on the PC's profiles: TFAC parses, clip
/// events, vowels and blinks select cells, and `Caps::face_tier` matches
/// each profile.
#[test]
fn the_faces_step_checks_tfac_cells_and_tiers_on_every_profile() {
    use castle64::selftest::faces;
    use trino_core::FaceTier;
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        let r = faces(&mut renderer).unwrap_or_else(|e| panic!("{profile:?}: {e}"));
        let want = if profile == SimProfile::Native {
            FaceTier::Joints
        } else {
            FaceTier::Cells
        };
        assert_eq!(r.tier, want, "{profile:?}");
        assert!(r.blink_ok && r.event_ok);
    }
}

/// The `render target` step (Bongo-Kart #184): the native profile shows
/// the target's picture through a sprite and a textured quad on both T&L
/// paths and keeps it a frame it isn't drawn; the console profiles refuse
/// it, as the consoles do.
#[test]
fn the_render_target_step_draws_on_the_native_profile_only() {
    use castle64::selftest::{TargetProbe, render_target};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        if profile != SimProfile::Native {
            assert_eq!(render_target(&mut renderer), Ok(TargetProbe::NoneHere));
            assert_eq!(trino_core::Renderer::stats(&renderer).targets_rejected, 1);
            continue;
        }
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(
                render_target(&mut renderer),
                Ok(TargetProbe::Probed),
                "GPU path {gpu}"
            );
        }
    }
}

/// The `mipmaps` step (Bongo-Kart #178): the native profile reads the far
/// checker's mean light on both T&L paths, and level 0 would alias (the
/// step fails with the chain off); the console profiles keep level 0.
#[test]
fn the_mipmaps_step_reads_the_mean_light_on_the_native_profile_only() {
    use castle64::selftest::{MipProbe, mipmaps};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        if profile != SimProfile::Native {
            assert_eq!(mipmaps(&mut renderer), Ok(MipProbe::LevelZero));
            continue;
        }
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(
                mipmaps(&mut renderer),
                Ok(MipProbe::Probed),
                "GPU path {gpu}"
            );
        }
        renderer.set_mipmaps(false);
        assert!(mipmaps(&mut renderer).is_err(), "level 0 alone must fail");
    }
}

/// The `additive` step (Bongo-Kart #179) on the native profile (both T&L
/// paths) and each console profile: the added card reads the backdrop plus
/// its light (drawn with alpha it would read the card alone, which the
/// step tells from the sum: the backdrop under the probes is lit).
#[test]
fn the_additive_step_adds_on_every_profile() {
    use castle64::selftest::additive;
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(
                additive(&mut renderer),
                Ok(true),
                "{profile:?}, GPU path {gpu}"
            );
        }
    }
}

/// The `scroll clamp decal` step (issue #186) on the native profile (both
/// T&L paths) and each console profile.
#[test]
fn the_scroll_clamp_decal_step_holds_on_every_profile() {
    use castle64::selftest::scroll_clamp_decal;
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(
                scroll_clamp_decal(&mut renderer),
                Ok(true),
                "{profile:?}, GPU path {gpu}"
            );
        }
    }
}

/// The `camera` step (issue #193) on the native profile (both T&L paths)
/// and each console profile: a 2 degree roll tilts a bar to where
/// `world_to_screen` puts its ends, a card stops at its projected edges,
/// a near plane of 0.3 clips a card 0.2 m ahead and keeps the z-buffer's
/// order.
#[test]
fn the_camera_step_rolls_projects_and_clips_on_every_profile() {
    use castle64::selftest::camera;
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(
                camera(&mut renderer),
                Ok(true),
                "{profile:?}, GPU path {gpu}"
            );
        }
    }
}

/// The `light terms` step (Bongo-Kart #181) on the native profile (both
/// T&L paths: the GPU T&L evaluates the sky, the ground and the rim, the CPU
/// path's lit copy too) and each console profile (the CPU T&L, like the
/// consoles).
#[test]
fn the_light_terms_step_lights_by_the_normal_on_every_profile() {
    use castle64::selftest::light_terms;
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        for gpu in [true, false] {
            renderer.set_hw_tnl(gpu);
            assert_eq!(
                light_terms(&mut renderer),
                Ok(true),
                "{profile:?}, GPU path {gpu}"
            );
        }
    }
}

/// The `lut mix` step (Bongo-Kart #181): the native profile's composite
/// mixes two LUTs' gradings, the console profiles draw what their bake
/// graded whatever the post settings say.
#[test]
fn the_lut_mix_step_mixes_on_the_full_tier_and_keeps_the_bake_elsewhere() {
    use castle64::selftest::lut_mix;
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        assert_eq!(lut_mix(&mut renderer), Ok(true), "{profile:?}");
    }
}

/// The `post` step (issue #64) on the native profile and each console
/// profile: the card is graded alike (the PC's LUT at run time, the
/// consoles' graded bake) and blooms or glows. Breaking each tier's half
/// fails it: no LUT on the native profile, the ungraded mesh or no halo
/// sprite on a console profile.
#[test]
fn the_post_step_grades_and_glows_on_every_profile_and_catches_its_breakages() {
    use castle64::selftest::{POST_CARD, POST_LUT, post};
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        assert_eq!(post(&mut renderer), Ok(true), "{profile:?}");
        if profile == SimProfile::Native {
            // The preset's post level Off keeps the grading and drops the
            // speed blur (and the bloom, checked after it).
            let mut q = trino_core::PresetTable::BUILT_IN.get(trino_core::QualityPreset::High);
            q.post = trino_core::PostSetting::Off;
            renderer.apply_quality(&q);
            assert_eq!(
                post(&mut renderer),
                Err("post: no speed blur beside the card")
            );
            q.post = trino_core::PostSetting::High;
            renderer.apply_quality(&q);
            assert_eq!(post(&mut renderer), Ok(true), "back to High");
            renderer.remove_lut(POST_LUT);
            assert!(post(&mut renderer).unwrap_err().contains("not graded"));
        } else {
            // The ungraded mesh: what a console bake that ignored
            // `grading` would draw.
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
            let raw = trino_asset_pipeline::bake_model(
                &root.join("assets/shared/models/proxies/selftest-post.prim.ron"),
                &Default::default(),
            )
            .unwrap();
            renderer.upload_mesh(POST_CARD, raw);
            assert!(
                post(&mut renderer).unwrap_err().contains("not graded"),
                "{profile:?}"
            );
            let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
                return;
            };
            renderer.remove_sprite(trino_core::Glow::SPRITE);
            assert_eq!(
                post(&mut renderer),
                Err("post: no glow beside the card"),
                "{profile:?}"
            );
        }
    }
}

/// The `quality` step (issue #55) on each simulated console: a fixed
/// preset (Low on the N64 with or without the Pak and on the 3DS, Medium on
/// the New 3DS), LOD bias 1, the baked particle caps.
#[test]
fn the_quality_step_reports_each_consoles_fixed_preset() {
    use castle64::selftest::quality;
    use trino_core::{HwTier, QualityPreset};
    let save_dir = tempfile::tempdir().unwrap();
    for (key, want) in [
        ("n64", QualityPreset::Low),
        ("n64x", QualityPreset::Low),
        ("3ds", QualityPreset::Low),
        ("3dsnew", QualityPreset::Medium),
    ] {
        let (profile, tier) = SimProfile::parse_tier(key).unwrap();
        let target = if tier == HwTier::Expanded {
            pc_target_on(profile, tier, save_dir.path())
        } else {
            pc_target(profile, save_dir.path())
        };
        let Some((mut renderer, mut platform)) = target else {
            return;
        };
        let q = quality(&mut renderer, &mut platform).unwrap();
        assert_eq!((q.preset, q.fixed, q.lod_pct), (want, true, 100), "{key}");
        assert!(q.particles > 0, "{key}");
    }
}

/// `[scenes.showcase]` baked by the PC pipeline, served by `PcPlatform`,
/// parsed by `BakedScene`: identical to the exported code, and playable
/// (the same `check_baked` the console self-tests run). No GPU needed.
#[test]
fn baked_showcase_matches_code_and_plays() {
    use trino_core::{Audio, Game};
    struct NullAudio;
    impl Audio for NullAudio {
        fn play_sound(&mut self, _: trino_core::SoundId) {}
        fn play_music(&mut self, _: trino_core::MusicId, _: bool) {}
        fn stop_music(&mut self) {}
        fn set_master_volume(&mut self, _: f32) {}
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let baked = engine_assets(&root, trino_asset_pipeline::Platform::Pc);
    let assets = trino_asset_pipeline::load_dir(baked, None).unwrap();
    let mut platform = PcPlatform::new(&SimProfile::N64.caps());
    for b in assets.blobs {
        platform.insert_blob(trino_core::BlobId(b.id), b.bytes);
    }
    showcase::check_baked(&platform, |g, input| {
        g.update(input, &mut NullAudio, 1.0 / 60.0)
    })
    .unwrap();
    // The scene carries typed data (issue #174): its blob is a v11 one, and
    // the pad's reference reads back as the exit marker's node.
    use trino_core::Platform as _;
    let blob = platform.blob(showcase::BAKED).unwrap();
    let scene = trino_core::BakedScene::parse(blob).unwrap();
    assert_eq!(scene.version(), trino_core::scene::TSCN_PROPS_VERSION);
    assert_eq!(scene.validate_props(), Ok(()));
    let pad = scene
        .nodes()
        .position(|n| n.name == "gameplay/warp-pad")
        .unwrap();
    let to = scene.props(pad).unwrap().get_ref("to").unwrap();
    assert_eq!(scene.node(to).name, "gameplay/warp-exit");
}

/// The PC input backend with nothing pressed — the console self-tests run
/// the same check against their shims.
#[test]
fn idle_input_checks_pass_on_pc() {
    let mut input = trino_platform_pc::PcInput::new();
    castle64::selftest::idle_input_checks(&mut input).unwrap();
}

/// Audio v2 on the PC backend (silent without a device, same voice
/// bookkeeping) — the console self-tests run the same check.
#[test]
fn audio_checks_pass_on_pc() {
    use trino_platform_pc::PcAudio;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let baked = engine_assets(&root, trino_asset_pipeline::Platform::Pc);
    let assets = trino_asset_pipeline::load_dir(baked, None).unwrap();
    let mut audio = PcAudio::new();
    for s in assets.sounds {
        audio
            .upload_sound_blob(trino_core::SoundId(s.id), &s.blob)
            .unwrap();
    }
    for m in assets.music {
        audio
            .upload_music_blob(trino_core::MusicId(m.id), &m.blob)
            .unwrap();
    }
    castle64::selftest::audio_checks(&mut audio).unwrap();
}

/// The `instancing` step on the native profile, where the PC counts the
/// copies and the GPU T&L split (issue #51, Phase 1: decided and reported,
/// drawn by the CPU path): one call is pixel- and work-identical to the
/// separate draws, every copy is counted as instanced, and every copy is
/// one the GPU path takes. The console profiles never take it.
#[test]
fn instancing_matches_separate_draws_and_counts_the_pc_gpu_split() {
    use castle64::selftest::{INSTANCES, instancing};
    use trino_core::Renderer;
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        assert_eq!(instancing(&mut renderer), Ok(true), "{profile:?}");
        let tnl = renderer.stats().tnl;
        assert_eq!(tnl.instanced, INSTANCES as u32, "{profile:?}");
        let off = renderer.pc_gpu_rejects();
        if profile == SimProfile::Native {
            assert_eq!(tnl.pc_gpu_draws, INSTANCES as u32);
            assert!(tnl.pc_gpu_tris > 0);
            assert_eq!(off, [0; trino_core::PcGpuReject::COUNT]);
        } else {
            assert_eq!((tnl.pc_gpu_draws, tnl.pc_gpu_tris), (0, 0), "{profile:?}");
            assert_eq!(off, [0; trino_core::PcGpuReject::COUNT]);
        }
    }
}

/// The `shadows` step at every PC profile's tier (ADR 0025): the map on
/// native, projected shadows on the 3DS, a blob and a projected post on
/// the N64; each counted under its own tier.
#[test]
fn the_shadows_step_passes_at_every_tier() {
    use trino_core::{Renderer, ShadowTier};
    let save_dir = tempfile::tempdir().unwrap();
    for (profile, tier) in [
        (SimProfile::Native, ShadowTier::Map),
        (SimProfile::N64, ShadowTier::Blob),
        (SimProfile::N3ds, ShadowTier::Planar),
    ] {
        let Some((mut renderer, mut platform)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        assert_eq!(
            castle64::selftest::shadows(&mut renderer, &mut platform),
            Ok(true),
            "{profile:?}"
        );
        assert_eq!(renderer.shadow_tier(), tier, "{profile:?}");
        castle64::selftest::shadow_scene(&mut renderer, Some(&trino_core::ShadowSettings::DEFAULT));
        let s = renderer.stats().shadows;
        match tier {
            ShadowTier::Map => assert_eq!((s.mapped, s.blobs, s.planar), (2, 0, 0)),
            ShadowTier::Planar => assert_eq!((s.mapped, s.blobs, s.planar), (0, 0, 2)),
            _ => assert_eq!((s.mapped, s.blobs, s.planar), (0, 1, 1)),
        }
    }
}

/// The `stereo` step (issue #63) reads both eyes on the PC's 3DS profile
/// and finds one picture, the mono one, on the profiles without a stereo
/// screen. The stats name each frame's eyes and why.
#[test]
fn the_stereo_step_reads_both_eyes_on_the_3ds_profile() {
    use castle64::selftest::StereoProbe;
    use trino_core::{Renderer, StereoMono};
    let save_dir = tempfile::tempdir().unwrap();
    for (profile, want) in [
        (SimProfile::N3ds, StereoProbe::Eyes { gpu_draws: 0 }),
        (SimProfile::N64, StereoProbe::Mono),
        (SimProfile::Native, StereoProbe::Mono),
    ] {
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        assert_eq!(
            castle64::selftest::stereo(&mut renderer),
            Ok(want),
            "{profile:?}"
        );
        // The step's last frame is the slider-at-0 one.
        let s = renderer.stats().stereo;
        let why = match want {
            StereoProbe::Eyes { .. } => StereoMono::Slider,
            _ => StereoMono::NoScreen,
        };
        assert_eq!((s.eyes, s.mono), (1, why), "{profile:?}");
    }
}

/// Evidence for issue #51: the `instancing` step's frame on the native
/// profile as separate draws, as one call, and their difference (black =
/// identical), side by side in `target/evidence/instancing/instancing.png`.
#[test]
#[ignore = "writes evidence PNGs: run with --ignored"]
fn instancing_evidence() {
    use castle64::selftest::{SLOTS_CARD, instancing_scene};
    use trino_core::{Camera3, Color, DEFAULT_LIGHT, Material, Renderer, Vec3};
    let save_dir = tempfile::tempdir().unwrap();
    let Some((mut r, _)) = pc_target(SimProfile::Native, save_dir.path()) else {
        return;
    };
    let (instances, palettes, params) = instancing_scene();
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * std::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let mut frames = Vec::new();
    for one_call in [false, true] {
        r.begin_frame(Color::BLACK);
        r.set_camera(&camera);
        r.set_light(&DEFAULT_LIGHT);
        if one_call {
            r.draw_model_instances_with(SLOTS_CARD, &instances, &palettes, &params);
        } else {
            for i in &instances {
                let p = i.params(&params, &palettes);
                r.draw_model_matrix(SLOTS_CARD, &i.matrix, Material::VertexLit, &p);
            }
        }
        r.end_frame();
        frames.push(r.read_offscreen());
    }
    let (w, h) = r.internal_size();
    let diff: Vec<u8> = frames[0]
        .chunks(4)
        .zip(frames[1].chunks(4))
        .flat_map(|(a, b)| {
            let d = |k: usize| (a[k] as i32 - b[k] as i32).unsigned_abs().min(255) as u8;
            [d(0), d(1), d(2), 255]
        })
        .collect();
    assert!(
        diff.chunks(4).all(|p| p[..3] == [0, 0, 0]),
        "one call = separate draws"
    );
    let gap = 8u32;
    let total_w = w * 3 + gap * 2;
    let mut out = vec![40u8; (total_w * h * 4) as usize];
    for (k, img) in [&frames[0], &frames[1], &diff].into_iter().enumerate() {
        let x0 = k as u32 * (w + gap);
        for y in 0..h {
            let src = &img[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
            let at = ((y * total_w + x0) * 4) as usize;
            out[at..at + src.len()].copy_from_slice(src);
        }
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/evidence/instancing");
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::create(dir.join("instancing.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), total_w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&out).unwrap();
}

/// Step `audio codecs` (issue #53) on the PC backend, offline: each frame
/// renders 1/60 s, so voices finish, streams drain and duck ramps move as
/// on a device. The output is audible (RMS) while the codec sounds play.
#[test]
fn audio_codecs_pass_on_pc() {
    use trino_platform_pc::PcAudio;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let baked = engine_assets(&root, trino_asset_pipeline::Platform::Pc);
    let assets = trino_asset_pipeline::load_dir(baked, None).unwrap();
    let mut audio = PcAudio::new_offline(48_000);
    for s in assets.sounds {
        audio
            .upload_sound_blob(trino_core::SoundId(s.id), &s.blob)
            .unwrap();
    }
    for m in assets.music {
        audio
            .upload_music_blob(trino_core::MusicId(m.id), &m.blob)
            .unwrap();
    }
    let mix = assets
        .mixer
        .expect("assets/audio.toml bakes to audio/mixer");
    trino_core::MixerConfig::parse(&mix)
        .unwrap()
        .apply(&mut audio);
    let music = trino_core::Audio::bus_volume(&audio, trino_core::Bus::Music);
    assert!((music - 0.8).abs() < 1e-3, "the project's mix: {music}");

    let mut buf = vec![0.0f32; 800 * 2];
    let (mut energy, mut samples) = (0.0f64, 0usize);
    let stats = castle64::selftest::audio_codecs(&mut audio, |a| {
        a.render(&mut buf);
        energy += buf.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>();
        samples += buf.len();
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let rms = (energy / samples as f64).sqrt();
    assert!(rms > 0.01, "the step was audible: rms {rms}");
    assert_eq!(stats.underruns, 0);
    assert!(stats.streamed_frames >= castle64::selftest::AUDIO_STREAM_MIN_SAMPLES);
    let music = trino_core::Audio::bus_volume(&audio, trino_core::Bus::Music);
    assert!((music - 0.8).abs() < 1e-3, "the step restores the buses");
}

/// Step `audio control` (Bongo-Kart #175, #177, #179) on the PC backend,
/// offline at 1/60 s a frame: every feature the PC reports is checked, and
/// the three pitches last 0.225, 0.45 and 0.9 s (to a frame).
#[test]
fn audio_control_passes_on_pc() {
    use trino_platform_pc::PcAudio;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let baked = engine_assets(&root, trino_asset_pipeline::Platform::Pc);
    let assets = trino_asset_pipeline::load_dir(baked, None).unwrap();
    let mut audio = PcAudio::new_offline(48_000);
    for s in assets.sounds {
        audio
            .upload_sound_blob(trino_core::SoundId(s.id), &s.blob)
            .unwrap();
    }
    for m in assets.music {
        audio
            .upload_music_blob(trino_core::MusicId(m.id), &m.blob)
            .unwrap();
    }
    assert_eq!(
        trino_core::Audio::audio_features(&audio),
        trino_core::AudioFeatures::ALL
    );
    let mut buf = vec![0.0f32; 800 * 2];
    let mut now = 0u32;
    let took = castle64::selftest::audio_control(&mut audio, |a| {
        a.render(&mut buf);
        now += 16_667;
        now
    })
    .unwrap_or_else(|e| panic!("{e}"));
    for (got, want) in took.into_iter().zip([225_000u32, 450_000, 900_000]) {
        assert!(got.abs_diff(want) <= 17_000, "{took:?}");
    }
    assert!(!trino_core::Audio::music_paused(&audio));
    assert_eq!(trino_core::Audio::music_position(&audio), None, "stopped");
}

/// The `ui layout` step (issue #58) on the native profile at 1080p, 4K and
/// 21:9: whole-pixel scaling, the stack centered, the same probes.
#[test]
fn the_ui_layout_step_passes_at_pc_resolutions() {
    let save_dir = tempfile::tempdir().unwrap();
    let Some((mut renderer, mut platform)) = pc_target(SimProfile::Native, save_dir.path()) else {
        return;
    };
    for (w, h) in [(1920, 1080), (3840, 2160), (2560, 1080)] {
        renderer.set_internal_size(w, h);
        assert_eq!(
            castle64::selftest::ui_layout(&mut renderer, &mut platform),
            Ok(true),
            "{w}x{h}"
        );
    }
}

/// The `accessibility` step (issue #60) probes on every PC profile: the
/// palette swap, the caption box (on the 3DS profile's touch screen too),
/// the high-contrast focus and the settings round trip.
#[test]
fn the_accessibility_step_passes_on_every_profile() {
    let save_dir = tempfile::tempdir().unwrap();
    for profile in [
        SimProfile::N64,
        SimProfile::N3ds,
        SimProfile::Native,
        SimProfile::Web,
    ] {
        let Some((mut renderer, mut platform)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        assert_eq!(
            castle64::selftest::accessibility(&mut renderer, &mut platform),
            Ok(true),
            "{profile:?}"
        );
    }
}

/// Step `clock rumble input` (Bongo-Kart #180, #182, #183) on the PC: the
/// wall clock, rumble at the player's 50 % where a pad can rumble and none
/// where nothing can, `rebind_key` (bound, then reset) once input is
/// published, and `save_image` beside the save; a bare platform keeps
/// neither.
#[test]
fn the_clock_rumble_input_step_passes_on_pc() {
    use trino_core::{Platform, RumbleSupport};
    use trino_platform_pc::input::InputRequest;
    let dir = tempfile::tempdir().unwrap();
    let mut p =
        PcPlatform::new(&SimProfile::Native.caps()).with_save_file(dir.path().join("s.sav"));
    let input = trino_platform_pc::PcInput::new();
    p.publish_input(&input);
    p.set_rumble_support(0, RumbleSupport::Ready);
    let r = castle64::selftest::clock_rumble_input(&mut p).unwrap();
    assert!(r.clock.is_some_and(|t| t > 1_700_000_000));
    assert_eq!(r.rumble, RumbleSupport::Ready);
    assert!(r.rebind && r.image, "{r:?}");
    assert!(dir.path().join("images/selftest.png").exists());
    assert!(matches!(
        p.take_input_request(),
        Some(InputRequest::BindKey(0, trino_core::Button::A, _))
    ));
    assert_eq!(p.take_input_request(), Some(InputRequest::Reset));
    assert_eq!(p.access().rumble, 100, "the player's setting is restored");

    let mut bare = PcPlatform::new(&SimProfile::N64.caps());
    bare.set_rumble_support(0, RumbleSupport::Unsupported);
    let r = castle64::selftest::clock_rumble_input(&mut bare).unwrap();
    assert!(!r.rebind && !r.image && r.rumble == RumbleSupport::Unsupported);
    // The line the emulator harnesses read.
    struct Line(PcPlatform, std::cell::RefCell<String>);
    impl Platform for Line {
        fn now_micros(&self) -> u64 {
            self.0.now_micros()
        }
        fn log(&self, m: &str) {
            self.1.borrow_mut().push_str(m);
        }
    }
    let mut l = Line(PcPlatform::new(&trino_core::Caps::PC), Default::default());
    castle64::selftest::log_clock_rumble_input(
        &mut l,
        &castle64::selftest::ClockRumbleInput {
            clock: Some(1_795_523_696),
            rumble: RumbleSupport::Disconnected,
            rebind: false,
            image: true,
        },
    );
    assert_eq!(
        l.1.into_inner(),
        "TRINO_STEP:clock rumble input ok clock=2026-11-24T12:34 rumble=disconnected rebind=0 image=1\n"
    );
}

/// Step `host services` (issue #200): on the PC (density 1.25, a fake browser,
/// a bad address refused and a good one never tried), on a bare platform with
/// the trait's defaults standing for a console, and failing for a "console"
/// that claims a service it hasn't.
#[test]
fn the_host_services_step_passes_on_pc_and_holds_a_console_to_its_defaults() {
    use trino_core::trace::TracePlatform;
    use trino_core::{OpenUrlError, Platform};

    // The PC: a window at 125 %, a browser that must not be asked.
    let mut p = PcPlatform::new(&SimProfile::Native.caps());
    p.set_display_density(1.25);
    p.set_url_opener(Some(Box::new(trino_platform_pc::url::NullOpener)));
    let r = castle64::selftest::host_services(&mut p).unwrap();
    assert!(!r.density_is_one && r.can_quit && r.can_open_url, "{r:?}");
    assert!(p.opened_urls().is_empty(), "the step opens no address");
    assert!(!p.take_quit_request(), "the step quits nothing it can quit");

    // A console, as the trait's defaults describe one.
    struct Console {
        claims_quit: bool,
        claims_url: bool,
        density: f32,
    }
    impl Platform for Console {
        fn now_micros(&self) -> u64 {
            0
        }
        fn log(&self, _: &str) {}
        fn trace_platform(&self) -> TracePlatform {
            TracePlatform::N64
        }
        fn display_density(&self) -> f32 {
            self.density
        }
        fn can_quit(&self) -> bool {
            self.claims_quit
        }
        fn can_open_url(&self) -> bool {
            self.claims_url
        }
    }
    let honest = Console {
        claims_quit: false,
        claims_url: false,
        density: 1.0,
    };
    let mut c = Console { ..honest };
    let r = castle64::selftest::host_services(&mut c).unwrap();
    assert!(r.density_is_one && !r.can_quit && !r.can_open_url);
    // The defaults themselves: documented no-ops.
    assert_eq!(
        c.open_url("https://example.com/"),
        Err(OpenUrlError::Unsupported)
    );
    c.request_quit();

    for (what, mut bad) in [
        (
            "quit",
            Console {
                claims_quit: true,
                ..honest
            },
        ),
        (
            "url",
            Console {
                claims_url: true,
                ..honest
            },
        ),
        (
            "density",
            Console {
                density: 2.0,
                ..honest
            },
        ),
        (
            "nan",
            Console {
                density: f32::NAN,
                ..honest
            },
        ),
        (
            "zero",
            Console {
                density: 0.0,
                ..honest
            },
        ),
    ] {
        assert!(
            castle64::selftest::host_services(&mut bad).is_err(),
            "a console that lies about {what} passed"
        );
    }

    // The line the emulator harnesses read.
    struct Line(std::cell::RefCell<String>);
    impl Platform for Line {
        fn now_micros(&self) -> u64 {
            0
        }
        fn log(&self, m: &str) {
            self.0.borrow_mut().push_str(m);
        }
    }
    let mut l = Line(Default::default());
    castle64::selftest::log_host_services(
        &mut l,
        &castle64::selftest::HostServices {
            density_is_one: false,
            can_quit: true,
            can_open_url: false,
        },
    );
    assert_eq!(
        l.0.into_inner(),
        "TRINO_STEP:host services ok density=other quit=1 url=0\n"
    );
}

/// The `trace` step's lines (issue #62) read on the host as the emulator
/// harnesses read them: a platform that records `log` around the PC's, the
/// lines collected by `trino-trace`, the step's names and nesting there.
#[test]
fn the_trace_step_lines_collect_on_the_host() {
    use std::cell::RefCell;
    struct Capture {
        inner: PcPlatform,
        log: RefCell<String>,
    }
    impl trino_core::Platform for Capture {
        fn now_micros(&self) -> u64 {
            self.inner.now_micros()
        }
        fn log(&self, message: &str) {
            self.log.borrow_mut().push_str(message);
        }
        fn trace_platform(&self) -> trino_core::trace::TracePlatform {
            self.inner.trace_platform()
        }
    }
    let save_dir = tempfile::tempdir().unwrap();
    let Some((mut renderer, platform)) = pc_target(SimProfile::N64, save_dir.path()) else {
        return;
    };
    let mut p = Capture {
        inner: platform,
        log: RefCell::new(String::new()),
    };
    let events = castle64::selftest::trace(&mut renderer, &mut p).unwrap();
    assert_eq!(events, 7);
    let t = trino_trace::collect(&p.log.borrow()).unwrap();
    let s = t.session(castle64::selftest::TRACE_SESSION).unwrap();
    assert_eq!(s.platform, "pc");
    for n in castle64::selftest::TRACE_NAMES {
        assert!(s.names.iter().any(|x| x == n), "{n}");
    }
    let depth = |n: &str| {
        s.zones
            .iter()
            .find(|z| s.name_of(z.name) == n)
            .map(|z| z.depth)
    };
    assert_eq!((depth("update"), depth("physics")), (Some(0), Some(1)));
    assert_eq!((depth("render"), depth("present")), (Some(0), Some(1)));
}

/// Evidence for issue #63: castle64's hub on the PC's 3DS profile in every
/// stereo view (the game's own `set_stereo`: convergence on the player, the
/// HUD 6 px out), each eye, and the touch screen under the anaglyph, in
/// `target/evidence/stereo/`.
#[test]
#[ignore = "writes evidence PNGs: run with --ignored"]
fn stereo_evidence() {
    use trino_core::{Eye, Game, Renderer};
    use trino_platform_pc::StereoView;
    let save_dir = tempfile::tempdir().unwrap();
    let Some((mut r, _)) = pc_target(SimProfile::N3ds, save_dir.path()) else {
        return;
    };
    struct Mute;
    impl trino_core::Audio for Mute {
        fn play_sound(&mut self, _: trino_core::SoundId) {}
        fn play_music(&mut self, _: trino_core::MusicId, _: bool) {}
        fn stop_music(&mut self) {}
        fn set_master_volume(&mut self, _: f32) {}
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/evidence/stereo");
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = r.internal_size();
    let save = |name: &str, w: u32, h: u32, rgba: &[u8]| {
        let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
        let mut e = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(rgba).unwrap();
    };
    for scene in castle64::perf::SCENES {
        let mut game =
            castle64::perf::scene_game(scene, trino_core::Vec2::new(w as f32, h as f32), &mut Mute);
        for view in StereoView::ALL {
            r.set_stereo_view(view);
            for _ in 0..2 {
                game.render(&mut r);
            }
            save(
                &format!("{}_{}", scene.name, view.key()),
                w,
                h,
                &r.read_offscreen(),
            );
            if view == StereoView::Anaglyph {
                assert_eq!(r.stats().stereo.eyes, 2, "{}", scene.name);
                save(
                    &format!("{}_eye_left", scene.name),
                    w,
                    h,
                    &r.read_eye(Eye::Left).unwrap(),
                );
                save(
                    &format!("{}_eye_right", scene.name),
                    w,
                    h,
                    &r.read_eye(Eye::Right).unwrap(),
                );
                let (bw, bh) = r.second_screen().map(|s| (s.x as u32, s.y as u32)).unwrap();
                save(
                    &format!("{}_bottom", scene.name),
                    bw,
                    bh,
                    &r.read_second_screen(),
                );
            }
        }
    }
}

/// The `anim graph` step's pose hash is pinned (`ANIM_GRAPH_HASH`): ares and
/// Azahar compare theirs with the PC's. A change to the graph runtime, the
/// strider's clips or its graph moves it on purpose: put the printed value
/// in `castle64::selftest::ANIM_GRAPH_HASH`.
#[test]
fn the_anim_graph_hash_is_pinned() {
    let save_dir = tempfile::tempdir().unwrap();
    let Some((mut renderer, mut platform)) = pc_target(SimProfile::Native, save_dir.path()) else {
        return;
    };
    let r = castle64::selftest::anim_graph(&mut renderer, &mut platform).unwrap();
    assert!(r.probed, "the posed strider is read back on the PC");
    assert_eq!(
        r.hash,
        castle64::selftest::ANIM_GRAPH_HASH,
        "set ANIM_GRAPH_HASH to {:#010x} (transitions {}, events {}, root {} mm)",
        r.hash,
        r.transitions,
        r.events,
        r.root_mm
    );
}

/// The `save recovery` step (issue #68) on a platform that saves the way
/// the N64 does — the EEPROM's A/B slots written a block at a time, the
/// header last — for both cartridge sizes, without an emulator.
#[test]
fn save_recovery_passes_on_an_eeprom_like_medium() {
    use trino_core::save::{self, Lz, Medium, SLOT_HEADER, WritePlan};
    use trino_core::{Platform, SaveError, SaveFault, SaveStatus};

    struct Ram(Vec<u8>);
    impl Medium for Ram {
        fn size(&self) -> usize {
            self.0.len()
        }
        fn read(&mut self, at: usize, buf: &mut [u8]) {
            buf.copy_from_slice(&self.0[at..at + buf.len()]);
        }
        fn write(&mut self, at: usize, data: &[u8]) {
            self.0[at..at + data.len()].copy_from_slice(data);
        }
    }
    struct Eeprom {
        m: Ram,
        pending: Option<(WritePlan, Vec<u8>, usize)>,
        status: SaveStatus,
    }
    impl Eeprom {
        fn block(m: &mut Ram, p: &mut (WritePlan, Vec<u8>, usize)) -> bool {
            let (plan, body, written) = p;
            if *written < plan.body_len {
                let n = 8.min(plan.body_len - *written);
                m.write(
                    plan.offset + SLOT_HEADER + *written,
                    &body[*written..*written + n],
                );
                *written += n;
                return false;
            }
            let h = *written - plan.body_len;
            if h < SLOT_HEADER {
                m.write(plan.offset + h, &plan.header[h..h + 8]);
                *written += 8;
            }
            *written >= plan.body_len + SLOT_HEADER
        }
        fn plan(&mut self, data: &[u8]) -> Result<(WritePlan, Vec<u8>, usize), SaveError> {
            let total = self.m.size();
            let mut body = vec![0u8; total];
            let mut scratch = vec![0u8; total];
            let plan = save::plan_write(
                &mut self.m,
                data,
                &mut body,
                &mut scratch,
                &mut Lz::default(),
            )?;
            Ok((plan, body, 0))
        }
    }
    impl Platform for Eeprom {
        fn now_micros(&self) -> u64 {
            0
        }
        fn log(&self, _: &str) {}
        fn save_capacity(&self) -> usize {
            save::capacity(self.m.size())
        }
        fn save_read(&mut self, buf: &mut [u8]) -> Result<usize, SaveError> {
            let mut scratch = vec![0u8; self.m.size()];
            let (n, st) = save::read_newest_status(&mut self.m, buf, &mut scratch);
            self.status = st;
            Ok(n)
        }
        fn save_write(&mut self, data: &[u8]) -> Result<(), SaveError> {
            self.pending = None;
            let mut p = self.plan(data)?;
            let mut steps = 0;
            while !Eeprom::block(&mut self.m, &mut p) {
                steps += 1;
                assert!(steps < 1000, "a save never finished");
            }
            Ok(())
        }
        fn save_begin(&mut self, data: &[u8]) -> Result<(), SaveError> {
            self.pending = Some(self.plan(data)?);
            Ok(())
        }
        fn save_step(&mut self, _: u32) -> Result<bool, SaveError> {
            let Some(p) = self.pending.as_mut() else {
                return Ok(true);
            };
            if Eeprom::block(&mut self.m, p) {
                self.pending = None;
                return Ok(true);
            }
            Ok(false)
        }
        fn save_status(&self) -> SaveStatus {
            self.status
        }
        fn save_fault(&mut self, fault: SaveFault) -> Result<(), SaveError> {
            self.pending = None;
            let mut scratch = vec![0u8; self.m.size()];
            save::medium_fault(&mut self.m, fault, &mut scratch)
                .then_some(())
                .ok_or(SaveError::Io)
        }
    }
    for size in [512usize, 2048] {
        let mut p = Eeprom {
            m: Ram(vec![0xFF; size]),
            pending: None,
            status: SaveStatus::Unknown,
        };
        castle64::selftest::save(&mut p).unwrap();
        castle64::selftest::save_recovery(&mut p).unwrap_or_else(|e| panic!("{size} B: {e}"));
    }
}

/// Physics 2.2 (issue #181) on the PC: the `physics` and `physics casts`
/// steps' turned venue and casts, run on the host without a renderer (the
/// self-test logic the consoles run, compiled for the PC). The steps fail
/// when a hash moves from its pin, so passing is the pin; the probe adds
/// the structure (rays that hit turned solids, the cost line's fields).
#[test]
fn physics_steps_pin_the_turned_venue_and_casts_on_pc() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let baked = engine_assets(&root, trino_asset_pipeline::Platform::Pc);
    let assets = trino_asset_pipeline::load_dir(baked, None).unwrap();
    let mut platform = PcPlatform::new(&SimProfile::N64.caps());
    for b in assets.blobs {
        platform.insert_blob(trino_core::BlobId(b.id), b.bytes);
    }
    let probe = castle64::selftest::physics(&mut platform).unwrap();
    // The aligned course is untouched by Physics 2.2.
    assert_eq!(probe.hash, castle64::selftest::PHYSICS_HASH);
    assert_eq!(probe.fx_hash, castle64::selftest::PHYSICS_FX_HASH);
    assert_eq!(probe.yaw_hash, castle64::selftest::PHYSICS_YAW_HASH);
    assert!(
        probe.yaw_hits >= 16,
        "rays that hit a turned solid: {}",
        probe.yaw_hits
    );
    // The cost line the consoles' runs print (`TRINO_PHYSICS_YAW_COST:`).
    castle64::selftest::log_physics(&mut platform, &probe);
    let casts = castle64::selftest::physics_casts(&mut platform).unwrap();
    assert_eq!(casts.cast_hash, castle64::selftest::PHYSICS_CAST_HASH);
    assert_eq!(casts.fx_mesh_hash, castle64::selftest::PHYSICS_FX_MESH_HASH);
    assert_eq!(
        casts.yaw_cast_hash,
        castle64::selftest::PHYSICS_YAW_CAST_HASH
    );
    assert!(
        casts.yaw_hits >= 16,
        "casts that hit a turned box: {}",
        casts.yaw_hits
    );
}

/// The liquids' probes where there are liquids: the PC and the Web profile,
/// on the renderer a browser runs too (`?selftest` probes the same frame
/// there, on WebGL2 and WebGPU).
#[test]
fn the_liquid_probes_pass_on_the_pc_and_the_web_profile() {
    for profile in [SimProfile::Native, SimProfile::Web] {
        let save_dir = tempfile::tempdir().unwrap();
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        for hw in [true, false] {
            renderer.set_hw_tnl(hw);
            assert_eq!(
                castle64::selftest::liquid(&mut renderer),
                Ok(true),
                "{profile:?}, gpu {hw}"
            );
        }
    }
}

/// The `draw 2d` step where the sprite filter is on (issue #249): the
/// console profiles above leave it out, and with it the turned cards.
#[test]
fn the_draw_2d_step_probes_the_sprite_filter_where_it_is_on() {
    for profile in [SimProfile::Native, SimProfile::Web] {
        let save_dir = tempfile::tempdir().unwrap();
        let Some((mut renderer, _)) = pc_target(profile, save_dir.path()) else {
            return;
        };
        assert!(trino_core::Renderer::caps(&renderer).sprite_filter);
        for (w, h) in [(640, 480), (480, 272), (1280, 720)] {
            renderer.set_internal_size(w, h);
            assert_eq!(
                castle64::selftest::draw_2d(&mut renderer),
                Ok(true),
                "{profile:?} at {w}x{h}"
            );
        }
    }
}

/// The `surface palette` step (issue #367, ADR 0123): each square of its two
/// rows has its entry's color, on both T&L paths.
#[test]
fn the_surface_palette_step_reads_every_layer() {
    use castle64::surface_palette as step;
    use trino_core::Renderer;
    use trino_core::palette::PaletteId;
    use trino_platform_pc::PaletteArray;
    let save_dir = tempfile::tempdir().unwrap();
    let Some((mut renderer, _)) = pc_target(SimProfile::Native, save_dir.path()) else {
        return;
    };
    for (name, model, n) in step::PALETTES {
        let id = PaletteId::from_name(name);
        renderer
            .upload_palette(id, &step::table(n))
            .expect("a table");
        for (k, which) in [PaletteArray::Color, PaletteArray::Maps]
            .into_iter()
            .enumerate()
        {
            let layers = trino_core::palette::array_layers(n);
            let data: Vec<_> = (0..layers).map(|i| step::layer(n, i)[k].clone()).collect();
            let levels: Vec<[&[u8]; 1]> = data.iter().map(|l| [l.as_slice()]).collect();
            let refs: Vec<&[&[u8]]> = levels.iter().map(|l| l.as_slice()).collect();
            assert!(renderer.upload_palette_layers(id, which, None, &refs));
        }
        renderer.upload_mesh(trino_core::ModelId::from_path(model), step::mesh(name, n));
    }
    let caps = *renderer.caps();
    let size = (caps.screen_width.into(), caps.screen_height.into());
    for gpu in [true, false] {
        renderer.set_hw_tnl(gpu);
        for _ in 0..2 {
            step::frame(&mut renderer);
        }
        let read = step::check(&caps, size, |x, y| renderer.read_pixel(x, y));
        assert!(matches!(read, Ok(Some(_))), "GPU path {gpu}: {read:?}");
    }
}
