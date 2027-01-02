//! Cascades off is what `main` draws (ADR 0135): a street under one map, in
//! the base tier and the linear one, against goldens drawn by the engine
//! before cascades existed (`tests/golden/pc/cascades_off_*.png`), with its
//! pipeline counts. This file uses only what that engine had, so it runs on
//! it too.
//!
//! A golden is held to the bytes (mean under 0.001, at most 1/255) on the
//! GPU that drew it: the Renoir iGPU, and lavapipe (`*.lavapipe.png`, CI's
//! Linux). Elsewhere a shadow that moved still fails.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use trino_asset_pipeline::{Pivot, Primitive, Shape};
use trino_core::lit::LinearLight;
use trino_core::render3d::{Camera3, Light};
use trino_core::trace::{self, TracePlatform, track};
use trino_core::{
    Color, LinearPasses, Material, ModelId, ModelParams, PrecompileRequest, Renderer, ShadowCast,
    ShadowSettings, Transform3, Vec3,
};
use trino_platform_pc::trace_host::TraceHost;
use trino_platform_pc::{PcRenderer, SimProfile};

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

const GROUND: ModelId = ModelId(0x6200);
const BEAM: ModelId = ModelId(0x6201);
const POST: ModelId = ModelId(0x6202);
const TOWER: ModelId = ModelId(0x6203);

fn headless() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            // The goldens are the GPU path's, whatever `TRINO_PC_TNL` says:
            // the two paths differ on a few edge pixels, as on `main`.
            r.set_hw_tnl(true);
            let boxed = |size, color| {
                Primitive {
                    shape: Shape::Box { size },
                    color,
                    pivot: Pivot::Bottom,
                    ..Primitive::default()
                }
                .build()
                .encode()
                .unwrap()
            };
            r.upload_mesh(GROUND, boxed([30.0, 1.0, 210.0], [210, 200, 175, 255]));
            r.upload_mesh(BEAM, boxed([3.0, 0.1, 0.1], [170, 120, 100, 255]));
            r.upload_mesh(POST, boxed([0.4, 3.0, 0.4], [170, 120, 100, 255]));
            r.upload_mesh(TOWER, boxed([3.0, 10.0, 3.0], [170, 120, 100, 255]));
            Some(r)
        }
        Err(e) => {
            if std::env::var("TRINO_REQUIRE_GPU").is_ok() {
                panic!("TRINO_REQUIRE_GPU set but no adapter: {e}");
            }
            eprintln!("skipping: no GPU adapter ({e})");
            None
        }
    }
}

fn frame(r: &mut PcRenderer, linear: bool) -> Vec<u8> {
    r.begin_frame(Color::rgb(140, 175, 220));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 6.0, -2.0),
        target: Vec3::new(0.0, 2.0, 22.0),
        fov_y: 55.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    });
    r.set_light(&Light {
        dir: Vec3::new(0.35, -0.8, 0.45),
        ambient: 0.45,
        ..Light::DEFAULT
    });
    r.set_shadows(Some(&ShadowSettings {
        distance: 220.0,
        color: Color::rgba(0, 0, 0, 200),
        soft_growth: 0.15,
        ..ShadowSettings::DEFAULT
    }));
    if linear {
        r.set_linear_light(Some(&LinearLight::DEFAULT));
    }
    let mut draw = |model, x: f32, y: f32, z: f32, shadow| {
        let at = Transform3 {
            position: Vec3::new(x, y, z),
            ..Default::default()
        };
        let params = ModelParams {
            shadow,
            ..ModelParams::DEFAULT
        };
        r.draw_model(model, &at, Material::VertexLit, &params);
    };
    draw(GROUND, 0.0, -1.0, 95.0, ShadowCast::None);
    draw(BEAM, 0.0, 1.15, 3.0, ShadowCast::Mesh);
    draw(TOWER, 0.0, 0.0, 148.0, ShadowCast::Mesh);
    for i in 0..11 {
        for x in [-6.0, 6.0] {
            draw(POST, x, 0.0, 9.0 + 12.0 * i as f32, ShadowCast::Mesh);
        }
    }
    r.end_frame();
    r.read_offscreen()
}

fn golden(r: &PcRenderer, img: &[u8], name: &str) {
    let (w, h) = r.internal_size();
    let adapter = r.adapter_info();
    let lavapipe = adapter.contains("llvmpipe");
    let bless = std::env::var("TRINO_BLESS").is_ok();
    let file = match lavapipe && !bless {
        true => format!("{name}.lavapipe.png"),
        false => format!("{name}.png"),
    };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/pc")
        .join(file);
    if bless {
        let file = std::fs::File::create(&path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(img).unwrap();
        return;
    }
    let file = std::io::BufReader::new(
        std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    );
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (w, h), "{name}");
    let pixels = (img.as_chunks::<4>().0.iter()).zip(buf.as_chunks::<4>().0);
    let diffs: Vec<u8> = pixels
        .map(|(a, b)| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap())
        .collect();
    let count = (w * h) as usize;
    if lavapipe || adapter.contains("RADV RENOIR") {
        let mean = diffs.iter().map(|&d| d as u64).sum::<u64>() as f64 / count as f64;
        let max = diffs.iter().max().copied().unwrap_or(0);
        assert!(mean < 0.001 && max <= 1, "{name}: mean {mean}, max {max}");
    } else {
        let far = diffs.iter().filter(|&&d| d > 8).count();
        assert!(far <= count / 200, "{name}: {far} pixels differ");
    }
}

#[test]
fn one_map_draws_what_main_draws() {
    let _g = gpu();
    // The pipelines a run without a warm-up builds, as on `main`.
    let Some(mut r) = headless() else { return };
    for (linear, name, pipes) in [
        (false, "cascades_off_base", 6),
        (true, "cascades_off_linear", 9),
    ] {
        let img = frame(&mut r, linear);
        assert_eq!(r.pipeline_counts().render_thread, pipes, "{name}");
        golden(&r, &img, name);
    }
    drop(r);
    // A full warm-up leaves the cascades' passes out: asking for them builds
    // more.
    let Some(mut r) = headless() else { return };
    let all = PrecompileRequest::EVERYTHING
        .with_linear(LinearPasses::default())
        .blocking();
    r.precompile(&all);
    let before = r.pipeline_counts().precompiled;
    r.precompile(&all.with_cascades());
    assert!(r.pipeline_counts().precompiled > before);
}

/// With one cascade (`cascades_off`), the GPU pass zones' names and count
/// match `main`'s (`["scene", "sun map", "shadow apply"]` on the base tier,
/// `["sun map", "scene"]` on the linear tier, and no `cascade N` zone).
/// Recorded when built with `--features trino-core/trace` (CI's Trace step).
#[test]
fn one_map_keeps_its_gpu_zones() {
    let _g = gpu();
    if !trace::ENABLED {
        let host = TraceHost::start(TracePlatform::Pc, "cascades-off", Box::new(|_| {}));
        assert!(host.is_none(), "no trace ring without trino-core/trace");
        return;
    }
    let Some(mut r) = headless() else { return };
    for (linear, want) in [
        (false, &["scene", "sun map", "shadow apply"][..]),
        (true, &["sun map", "scene"][..]),
    ] {
        let lines = Rc::new(RefCell::new(String::new()));
        let sink = lines.clone();
        let mut host = TraceHost::start(
            TracePlatform::Pc,
            "cascades-off",
            Box::new(move |l: &str| sink.borrow_mut().push_str(l)),
        )
        .expect("the ring installs");
        for _ in 0..8 {
            let _ = frame(&mut r, linear);
            host.frame();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let has_timestamps = r.has_gpu_timer();
        host.finish();
        let t = trino_trace::collect(&lines.borrow()).unwrap();
        let s = t.session("cascades-off").unwrap();
        assert_eq!(s.frames.len(), 8);
        if !has_timestamps {
            eprintln!("adapter has no timestamp queries: skipping GPU zones");
            return;
        }
        let gpu_zones: Vec<&str> = s
            .zones
            .iter()
            .filter(|z| z.track == track::GPU)
            .map(|z| s.name_of(z.name))
            .filter(|n| *n != "gpu frame")
            .collect();
        assert!(
            !gpu_zones.iter().any(|n| n.starts_with("cascade ")),
            "linear {linear}: cascade zone appeared when off: {gpu_zones:?}"
        );
        let first = gpu_zones
            .windows(want.len())
            .position(|w| w == want)
            .unwrap_or_else(|| panic!("linear {linear}: {want:?} not found in {gpu_zones:?}"));
        assert!(first <= 3 * want.len(), "linear {linear}: {gpu_zones:?}");
        let tail = &gpu_zones[first..];
        assert_eq!(
            tail.len() % want.len(),
            0,
            "linear {linear}: zone count drifted across frames: {gpu_zones:?}"
        );
        assert!(
            tail.len() >= 3 * want.len(),
            "linear {linear}: too few GPU frames read back: {gpu_zones:?}"
        );
        for chunk in tail.chunks_exact(want.len()) {
            assert_eq!(chunk, want, "linear {linear}");
        }
    }
}
