//! Pipelines at their first use, and the warm-up without threads (issue #417,
//! ADR 0113): a frame builds only what it draws; the Web's warm-up (run here
//! by a test hook) hands over one step after a frame and waits for the GPU to
//! be through it, counts only what it compiled, and fills the families frames
//! already draw from without building a pipeline twice. GPU-gated like the
//! goldens.

use trino_asset_pipeline::primitive::{Pivot, Primitive, Shape};
use trino_core::lit::LinearLight;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::water::Water;
use trino_core::{
    Blend, Color, Material, ModelId, ModelParams, PostSettings, PrecompileRequest, QualitySettings,
    Rect, Renderer, ScenePrecision, ShadowCast, ShadowPlane, ShadowSettings, Transform3, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const CRATE: ModelId = ModelId(1);

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            r.set_internal_size(320, 180);
            r.set_hw_tnl(true);
            let mesh = Primitive {
                shape: Shape::Box {
                    size: [1.0, 1.0, 1.0],
                },
                color: [180, 150, 110, 255],
                pivot: Pivot::Bottom,
                segments: 1,
                ..Primitive::default()
            };
            r.upload_mesh(CRATE, mesh.build().encode().unwrap());
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

/// A solid box, a see-through one and a panel: three kinds of draw.
fn scene(r: &mut PcRenderer) {
    r.begin_frame(Color::rgb(60, 80, 110));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 3.0, -6.0),
        target: Vec3::new(0.0, 0.4, 0.0),
        ..Camera3::DEFAULT
    });
    r.set_light(&DEFAULT_LIGHT);
    let at = |x: f32| Transform3 {
        position: Vec3::new(x, 0.0, 0.0),
        ..Transform3::default()
    };
    r.draw_model(CRATE, &at(-1.0), Material::VertexLit, &ModelParams::DEFAULT);
    let glass = ModelParams::tinted(Color::rgba(120, 180, 230, 120));
    r.draw_model(CRATE, &at(1.0), Material::VertexLit, &glass);
    r.fill_rect(Rect::new(8.0, 8.0, 60.0, 20.0), Color::WHITE);
    r.end_frame();
}

/// A loading screen's frame: nothing drawn, so nothing built but by the
/// warm-up.
fn blank(r: &mut PcRenderer) {
    r.begin_frame(Color::BLACK);
    r.end_frame();
}

fn total(r: &PcRenderer) -> u32 {
    let c = r.pipeline_counts();
    c.render_thread + c.precompiled
}

/// At the Low preset, what exists when the first frame is drawn is what the
/// renderer is made with (the two full-screen copies) and what that frame
/// draws, however much was asked to be warmed.
#[test]
fn the_first_frame_at_low_builds_what_it_draws() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Web) else {
        return;
    };
    // What the Web host does: MSAA on, then the preset that turns it off.
    r.set_msaa(true);
    r.apply_quality(&QualitySettings::LOW);
    r.pace_precompile();
    let made = r.pipeline_counts();
    assert_eq!(total(&r), 2, "the copy to the screen and the N64's VI");
    r.precompile(&PrecompileRequest::CURRENT);
    assert_eq!(total(&r), 2, "asking builds nothing");
    scene(&mut r);
    // The solid box, the see-through one, the panel and the upscale of the
    // 3D (Low draws it at 0.75).
    assert_eq!(
        r.pipeline_counts().render_thread - made.render_thread,
        4,
        "{:?}",
        r.pipeline_counts()
    );
    assert!(
        r.pipeline_counts().precompiled <= 1,
        "one step was handed over, after the frame"
    );
    assert_eq!(r.pipeline_counts().unscoped, 0, "counted and cached");
}

/// The warm-up without threads: one step, and no other until the GPU is
/// through it (the gate stands for a GPU that is not), so a frame waits for
/// one at most; `done` counts none of it before. Frames go on stepping it to
/// the end.
#[test]
fn a_paced_warm_up_waits_for_the_gpu() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.pace_precompile();
    let gate = r.hold_precompile();
    let start = r.precompile(&PrecompileRequest::EVERYTHING);
    assert!(start.total > 0 && start.done == 0, "{start:?}");
    let before = total(&r);
    for _ in 0..4 {
        blank(&mut r);
        assert_eq!(total(&r) - before, 1, "one pipeline, then the wait");
        let s = r.precompile_status();
        assert_eq!(s.done, 0, "nothing is compiled yet: {s:?}");
    }
    gate.release();
    let t0 = std::time::Instant::now();
    let (mut last, mut done, mut steps) = (total(&r), 0, 0);
    while !r.precompile_status().is_done() {
        r.wait_gpu();
        blank(&mut r);
        let made = total(&r) - last;
        // A pipeline of a family, or a pass that is none (the biggest is
        // the post stack's chain: 9 with the pipeline that copies the
        // multisampled depth, ADR 0137).
        assert!(made <= 9, "one frame made {made} pipelines");
        let s = r.precompile_status();
        assert!(s.done >= done && s.done <= s.total, "{s:?}");
        (last, done, steps) = (total(&r), s.done, steps + 1);
        assert!(t0.elapsed().as_secs() < 300, "{s:?}");
    }
    assert!(steps > 100, "spread over frames: {steps}");
    assert_eq!(r.precompile(&PrecompileRequest::EVERYTHING).total, 0);
}

/// A frame that draws from families still queued builds its own pipelines
/// of them; the warm-up fills the rest of the same families, and no
/// pipeline is built twice.
#[test]
fn the_warm_up_fills_what_frames_left() {
    let _g = gpu();
    let (Some(mut whole), Some(mut r)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    whole.set_msaa(true);
    whole.precompile(&PrecompileRequest::CURRENT.blocking());
    scene(&mut whole);
    r.set_msaa(true);
    r.pace_precompile();
    r.precompile(&PrecompileRequest::CURRENT);
    let before = r.pipeline_counts().render_thread;
    scene(&mut r);
    assert!(
        r.pipeline_counts().render_thread > before,
        "the frame came first: it built what it drew"
    );
    let t0 = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        r.wait_gpu();
        blank(&mut r);
        assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
    }
    assert_eq!(total(&r), total(&whole));
    assert_eq!(r.precompile(&PrecompileRequest::CURRENT).total, 0);
    let after = r.pipeline_counts().render_thread;
    scene(&mut r);
    assert_eq!(r.pipeline_counts().render_thread, after);
    assert_eq!(r.read_offscreen(), whole.read_offscreen(), "same picture");
}

/// What a level shows after its opening: glass, an additive glow, a cast
/// shadow and water, over the opaque box its first frames drew.
#[derive(Clone, Copy, Default)]
struct Look {
    post: Option<PostSettings>,
    linear: bool,
    later: bool,
}

/// The pipelines the frame compiled on the render thread.
fn level(r: &mut PcRenderer, look: Look) -> u32 {
    let before = r.pipeline_counts().render_thread;
    r.begin_frame(Color::rgb(60, 80, 110));
    r.set_post(look.post.as_ref());
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 3.0, -6.0),
        target: Vec3::new(0.0, 0.4, 0.0),
        ..Camera3::DEFAULT
    });
    r.set_light(&DEFAULT_LIGHT);
    if look.linear {
        r.set_linear_light(Some(&LinearLight::from_light(&DEFAULT_LIGHT)));
    }
    r.set_shadows(Some(&ShadowSettings::DEFAULT));
    r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    r.set_water(1.0, &[]);
    let at = |x: f32| Transform3 {
        position: Vec3::new(x, 0.0, 0.0),
        ..Transform3::default()
    };
    let draw = |r: &mut PcRenderer, x: f32, params: &ModelParams| {
        r.draw_model(CRATE, &at(x), Material::VertexLit, params);
    };
    draw(r, -2.0, &ModelParams::DEFAULT);
    if look.later {
        let glass = ModelParams::tinted(Color::rgba(120, 180, 230, 120));
        draw(r, -0.7, &glass);
        let glow = ModelParams {
            blend: Blend::Add,
            ..ModelParams::DEFAULT
        };
        draw(r, 0.7, &glow);
        let shaded = ModelParams {
            shadow: ShadowCast::Mesh,
            ..ModelParams::DEFAULT
        };
        draw(r, 2.0, &shaded);
        let water = ModelParams {
            water: Some(Water::DEFAULT),
            ..ModelParams::DEFAULT
        };
        draw(r, 3.3, &water);
    }
    r.end_frame();
    r.pipeline_counts().render_thread - before
}

/// Loading frames until the warm-up, and what it went on to cover, is over.
fn drain(r: &mut PcRenderer) {
    let t0 = std::time::Instant::now();
    loop {
        while !r.precompile_status().is_done() {
            r.wait_gpu();
            blank(r);
            assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
        }
        // (A warm-up that ends may have more to look for.)
        blank(r);
        blank(r);
        if r.precompile_status().is_done() {
            return;
        }
    }
}

/// The Web's host asks for `CURRENT` before the first frame, when the post
/// stack is not in use yet. Once a frame draws with it, the same request
/// covers its passes, with nothing asked again: what comes later compiles
/// nothing in a frame.
#[test]
fn a_current_warm_up_follows_the_frames_into_the_post_stack() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Web) else {
        return;
    };
    r.apply_quality(&QualitySettings::HIGH);
    r.pace_precompile();
    r.precompile(&PrecompileRequest::CURRENT);
    drain(&mut r);
    let look = Look {
        post: Some(PostSettings::FILMIC),
        ..Look::default()
    };
    assert!(level(&mut r, look) > 0, "the post stack is new to it");
    drain(&mut r);
    let later = Look {
        later: true,
        ..look
    };
    assert_eq!(level(&mut r, later), 0);
    assert_eq!(level(&mut r, later), 0);
}

/// The PC's start asks for `EVERYTHING`, which can't know that a game draws
/// under linear light or in 32 bits: the first frame that does compiles
/// what it binds, and the workers the rest of those families.
#[test]
fn what_a_frame_opens_outside_the_request_is_filled_behind_it() {
    let _g = gpu();
    let filmic = PostSettings {
        precision: ScenePrecision::Bits32,
        ..PostSettings::FILMIC
    };
    let linear = Look {
        linear: true,
        ..Look::default()
    };
    let packed = Look {
        post: Some(filmic),
        ..Look::default()
    };
    for (name, look) in [("linear light", linear), ("32 bits", packed)] {
        let Some(mut r) = headless(SimProfile::Native) else {
            return;
        };
        if look.post.is_some() && !r.post_packed() {
            continue;
        }
        r.precompile(&PrecompileRequest::EVERYTHING.blocking());
        assert!(level(&mut r, look) > 0, "{name}: not asked for");
        drain(&mut r);
        let later = Look {
            later: true,
            ..look
        };
        // (The shadow and the water are other passes of the tier, or none:
        // only what the first frame's families hold is promised.)
        let built = level(&mut r, later);
        assert_eq!(built, 0, "{name}");
    }
}

/// A game's request made before the host's own, default one (the Web's
/// `WebConfig::precompile`) stands: its precision's passes are the ones
/// built. Where the game named none, the host's is.
#[test]
fn a_default_request_does_not_undo_the_games() {
    let _g = gpu();
    let everything = PrecompileRequest::EVERYTHING;
    let packed = everything.with_precision(ScenePrecision::Bits32);
    for (game, host) in [(packed, everything), (PrecompileRequest::CURRENT, packed)] {
        let Some(mut r) = headless(SimProfile::Native) else {
            return;
        };
        if !r.post_packed() {
            return;
        }
        r.pace_precompile();
        let gate = r.hold_precompile();
        r.precompile(&game);
        r.precompile_default(&host);
        gate.release();
        drain(&mut r);
        assert!(!r.float_passes(ScenePrecision::Bits32).is_empty());
        assert!(r.float_passes(ScenePrecision::Bits64).is_empty());
    }
}
