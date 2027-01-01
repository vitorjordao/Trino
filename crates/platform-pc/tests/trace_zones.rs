//! The PC's trace (issue #62) through the public API: `TraceHost` installs
//! the ring, a headless frame records the renderer's CPU zones (draw, batch,
//! encode, queue submit, present), its counters and frame marks, and — on an
//! adapter with timestamp queries — the GPU passes on the `gpu` track; the
//! lines collect into a session `trino-trace` reads.
//!
//! The zones exist only with `trino-core/trace`:
//! `cargo test -p trino-platform-pc --features trino-core/trace --test trace_zones`
//! (CI's lint job). Without the feature the test checks that nothing records.

use std::cell::RefCell;
use std::rc::Rc;

use trino_asset_pipeline::primitive::{Pivot, Primitive, Shape};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::trace::{self, TracePlatform, track};
use trino_core::{Color, Material, ModelId, ModelParams, Renderer, Transform3, Vec3};
use trino_platform_pc::trace_host::TraceHost;
use trino_platform_pc::{PcRenderer, SimProfile};

const BOX: ModelId = ModelId(7);

#[test]
fn a_traced_pc_frame_records_cpu_and_gpu_zones() {
    let lines = Rc::new(RefCell::new(String::new()));
    let sink = lines.clone();
    let host = TraceHost::start(
        TracePlatform::Pc,
        "pc-test",
        Box::new(move |l: &str| sink.borrow_mut().push_str(l)),
    );
    if !trace::ENABLED {
        assert!(host.is_none(), "no ring without the feature");
        assert!(!trace::is_on());
        return;
    }
    let mut host = host.expect("the ring installs");
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            host.finish();
            return;
        }
    };
    r.set_internal_size(320, 180);
    let mesh = Primitive {
        shape: Shape::Box {
            size: [1.0, 1.0, 1.0],
        },
        color: [200, 120, 40, 255],
        pivot: Pivot::Center,
        ..Primitive::default()
    }
    .build()
    .encode()
    .unwrap();
    r.upload_mesh(BOX, mesh);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 1.0, -3.0),
        target: Vec3::ZERO,
        fov_y: 1.0,
        ..Camera3::DEFAULT
    };
    // Enough frames for the timestamps of the first ones to read back.
    for _ in 0..8 {
        r.begin_frame(Color::BLACK);
        r.set_camera(&camera);
        r.set_light(&DEFAULT_LIGHT);
        r.draw_model(
            BOX,
            &Transform3::default(),
            Material::VertexLit,
            &ModelParams::DEFAULT,
        );
        r.end_frame();
        host.frame();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let gpu_timestamps = r.has_gpu_timer();
    host.finish();
    assert!(!trace::is_on(), "finish uninstalls");

    let t = trino_trace::collect(&lines.borrow()).unwrap();
    let s = t.session("pc-test").unwrap();
    assert_eq!(s.platform, "pc");
    assert_eq!(s.frames.len(), 8);
    let names = |trk: u8| -> Vec<&str> {
        s.zones
            .iter()
            .filter(|z| z.track == trk)
            .map(|z| s.name_of(z.name))
            .collect()
    };
    let cpu = names(track::CPU);
    for want in ["draw", "batch", "end", "encode", "queue submit", "present"] {
        assert!(cpu.contains(&want), "{want} missing from {cpu:?}");
    }
    // `end` holds the encode, the submit and the present of its frame.
    let end = s.zones.iter().find(|z| s.name_of(z.name) == "end").unwrap();
    let encode = s
        .zones
        .iter()
        .find(|z| s.name_of(z.name) == "encode" && z.start >= end.start)
        .unwrap();
    assert!(encode.depth > end.depth && encode.end() <= end.end());
    let draws: Vec<u64> = s
        .counters
        .iter()
        .filter(|c| s.name_of(c.name) == "draws")
        .map(|c| c.value)
        .collect();
    assert_eq!(draws, [1; 8]);
    if gpu_timestamps {
        let gpu = names(track::GPU);
        assert!(
            gpu.contains(&"gpu frame") && gpu.contains(&"scene"),
            "GPU zones: {gpu:?}"
        );
        every_pass_has_its_zone(&mut r);
    } else {
        eprintln!("this adapter has no timestamp queries: no GPU zones");
    }
}

/// The parts of a frame that has them all, in its order, on the GPU's
/// track: under the linear tier its maps come before the scene, under the
/// base light the map comes after it.
fn every_pass_has_its_zone(r: &mut PcRenderer) {
    use trino_core::lit::{LinearBlend, LinearLight};
    use trino_core::{
        AmbientOcclusion, Atmosphere, Bloom, LightShadow, LocalLight, PostSettings, ShadowCast,
        ShadowSettings, SpeedBlur,
    };
    let after_the_depth = [
        "ao raw",
        "ao blur",
        "ao apply",
        "sun shafts",
        "atmosphere",
        "bloom",
        "speed blur",
        "composite",
        "2d",
    ];
    let lamp = LocalLight::point(Vec3::new(1.0, 1.5, -1.0), Color::WHITE, 5.0);
    // With MSAA the occlusion starts with the depth's copy (ADR 0137).
    for (linear, msaa) in [(true, false), (false, false), (false, true)] {
        r.set_msaa(msaa);
        let rest: Vec<&str> = (msaa.then_some("ao depth").into_iter())
            .chain(after_the_depth)
            .collect();
        let lines = Rc::new(RefCell::new(String::new()));
        let sink = lines.clone();
        let mut host = TraceHost::start(
            TracePlatform::Pc,
            "pc-passes",
            Box::new(move |l: &str| sink.borrow_mut().push_str(l)),
        )
        .expect("the ring installs again");
        for k in 0..8 {
            r.begin_frame(Color::rgb(90, 120, 160));
            r.set_camera(&Camera3 {
                eye: Vec3::new(0.0, 1.0, -3.0),
                target: Vec3::ZERO,
                ..Camera3::DEFAULT
            });
            r.set_light(&DEFAULT_LIGHT);
            r.set_shadows(Some(&ShadowSettings::default()));
            r.set_ambient_occlusion(Some(&AmbientOcclusion::DEFAULT));
            r.set_atmosphere(Some(
                &Atmosphere {
                    shafts: 0.5,
                    ..Atmosphere::DUSK
                }
                .with_sun(Vec3::new(0.0, 0.1, 1.0)),
            ));
            r.set_post(Some(&PostSettings {
                bloom: Some(Bloom::DEFAULT),
                ..PostSettings::DEFAULT
            }));
            r.set_speed_blur(Some(&SpeedBlur {
                strength: 0.5,
                ..SpeedBlur::DEFAULT
            }));
            if linear {
                r.set_linear_blend(Some(&LinearBlend::ALL));
                r.set_linear_light(Some(&LinearLight::from_light(&DEFAULT_LIGHT)));
                r.set_local_lights(&[lamp]);
                r.set_light_shadows(&[LightShadow::of(&lamp)]);
            }
            // (The lamp's map is kept while nothing moves.)
            r.draw_model(
                BOX,
                &Transform3 {
                    position: Vec3::new(k as f32 * 0.05, 0.0, 0.0),
                    ..Transform3::default()
                },
                Material::VertexLit,
                &ModelParams {
                    shadow: ShadowCast::Mesh,
                    ..ModelParams::DEFAULT
                },
            );
            r.fill_rect(trino_core::Rect::new(4.0, 4.0, 20.0, 10.0), Color::WHITE);
            r.end_frame();
            host.frame();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        host.finish();
        let t = trino_trace::collect(&lines.borrow()).unwrap();
        let s = t.session("pc-passes").unwrap();
        let gpu: Vec<&str> = (s.zones.iter())
            .filter(|z| z.track == track::GPU)
            .map(|z| s.name_of(z.name))
            .filter(|n| *n != "gpu frame")
            .collect();
        let maps: &[&str] = if linear {
            &["sun map", "lamp maps", "scene"]
        } else {
            &["scene", "sun map", "shadow apply"]
        };
        let want: Vec<&str> = maps.iter().chain(&rest).copied().collect();
        println!("linear {linear}, msaa {msaa}: {gpu:?}");
        // The GPU answers frames later: the first zones are of the frames
        // before this session.
        let first = gpu.windows(want.len()).position(|w| w == want);
        let first =
            first.unwrap_or_else(|| panic!("linear {linear}, msaa {msaa}: {want:?} in {gpu:?}"));
        assert!(first <= 3 * want.len(), "{gpu:?}");
        assert!(gpu.len() >= first + 3 * want.len(), "{gpu:?}");
        for frame in gpu[first..].chunks_exact(want.len()) {
            assert_eq!(frame, want, "linear {linear}, msaa {msaa}");
        }
    }
}
