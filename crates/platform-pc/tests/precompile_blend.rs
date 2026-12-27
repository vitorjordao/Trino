//! The linear blend's pipelines in a precompile request (issue #307,
//! ADR 0068, 0031): a game that names its blend and its lights at the load
//! draws every frame of them, single-sampled or not, under the post stack or
//! not, without building a pipeline in one, and gets a cold renderer's
//! picture; a request made while another runs goes behind it. GPU-gated like
//! the goldens.
//!
//! One warmed renderer is alive at a time: each holds some 650 pipelines (990
//! with both precisions), and the GPU of a virtual Mac (`Apple Paravirtual
//! device`, CI's) refuses the next with about 1,200 of them alive. So the
//! renderer to compare with draws its pictures first, and goes ([`cold`]).

use trino_core::lit::{LinearBlend, LinearLight};
use trino_core::water::Water;
use trino_core::{
    AmbientOcclusion, Atmosphere, Blend, Camera3, Color, DynVertex, DynamicMesh, LightShadow,
    LinearPasses, LocalLight, Mat34, Material, ModelId, ModelParams, PostSettings,
    PrecompileRequest, Rect, Renderer, ScenePrecision, ShadowCast, ShadowPlane, ShadowSettings,
    ShadowTier, SpriteId, SpriteParams, Transform3, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

const SLAB: ModelId = ModelId(0x3071);
const PANE: SpriteId = SpriteId(0x3072);

fn headless() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(240, 136);
            r.set_hw_tnl(true);
            r.upload_mesh(SLAB, slab());
            let texels: Vec<u8> = (0..16u8)
                .flat_map(|k| [200, 160, 90, if k % 2 == 0 { 255 } else { 120 }])
                .collect();
            r.upload_sprite(PANE, 4, 4, &texels);
            r.begin_frame(Color::BLACK);
            r.end_frame();
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

const QUAD: [u16; 6] = [0, 1, 2, 0, 2, 3];

/// A unit square facing up.
fn square() -> [DynVertex; 4] {
    [(-0.5, -0.5), (-0.5, 0.5), (0.5, 0.5), (0.5, -0.5)].map(|(x, z)| DynVertex {
        uv: Vec2::new(x + 0.5, z + 0.5),
        ..DynVertex::new(Vec3::new(x, 0.0, z), Vec3::new(0.0, 1.0, 0.0), Color::WHITE)
    })
}

fn slab() -> Vec<u8> {
    let verts = square();
    let mesh = DynamicMesh::new(&verts, &QUAD);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

const LAMP: LocalLight =
    LocalLight::point(Vec3::new(0.4, 1.6, -0.6), Color::rgb(255, 210, 160), 6.0)
        .with_intensity(2.0);

/// One kind of frame.
#[derive(Clone, Copy, Debug)]
struct Kind {
    blend: Option<LinearBlend>,
    linear: bool,
    marked: bool,
    msaa: bool,
    post: bool,
    /// The post stack's scene in 32 bits.
    half: bool,
    /// The CPU path draws the models.
    cpu: bool,
    tier: ShadowTier,
}

const SCENE: LinearBlend = LinearBlend {
    scene: true,
    ui: false,
    text: false,
};
const FLAT: LinearBlend = LinearBlend {
    scene: false,
    ui: true,
    text: true,
};

/// Every kind of draw: opaque, each blend (plain, textured, double-sided),
/// water, a billboard, 2D; with shadows, occlusion and the atmosphere.
fn frame(r: &mut PcRenderer, k: Kind) -> (Vec<u8>, u32) {
    r.set_hw_tnl(!k.cpu);
    r.set_msaa(k.msaa);
    r.begin_frame(Color::rgb(40, 60, 90));
    r.set_linear_blend(k.blend.as_ref());
    let post = PostSettings {
        precision: match k.half {
            true => ScenePrecision::Bits32,
            false => ScenePrecision::Bits64,
        },
        ..PostSettings::FILMIC
    };
    r.set_post(k.post.then_some(&post));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 2.6, -4.2),
        target: Vec3::new(0.0, 0.3, 0.0),
        fov_y: 0.9,
        ..Camera3::DEFAULT
    });
    if k.linear {
        r.set_linear_light(Some(&LinearLight::DEFAULT));
    }
    r.set_local_lights(&[LAMP]);
    if k.marked {
        r.set_light_shadows(&[LightShadow::of(&LAMP)]);
    }
    r.set_shadows(Some(&ShadowSettings {
        tier_max: k.tier,
        ..ShadowSettings::DEFAULT
    }));
    r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    r.set_ambient_occlusion(Some(&AmbientOcclusion::DEFAULT));
    r.set_atmosphere(Some(&Atmosphere::DEFAULT));
    r.set_water(1.0, &[]);
    let at = |x: f32, y: f32, z: f32, s: f32| -> Mat34 {
        Transform3 {
            position: Vec3::new(x, y, z),
            scale: Vec3::new(s, s, s),
            ..Transform3::default()
        }
        .matrix()
    };
    let mut draw = |m: Mat34, p: &ModelParams| {
        r.draw_model_matrix(SLAB, &m, Material::VertexLit, p);
    };
    draw(at(0.0, 0.0, 0.0, 6.0), &ModelParams::DEFAULT);
    let caster = ModelParams {
        shadow: ShadowCast::Mesh,
        ..ModelParams::tinted(Color::rgb(220, 120, 90))
    };
    draw(at(0.0, 0.9, 0.0, 0.8), &caster);
    for (i, blend) in [Blend::Alpha, Blend::Add, Blend::Multiply]
        .into_iter()
        .enumerate()
    {
        for (j, texture) in [None, Some(PANE)].into_iter().enumerate() {
            let p = ModelParams {
                blend,
                texture,
                double_sided: j == 1,
                gloss: 90 * j as u8,
                ..ModelParams::tinted(Color::rgba(120, 180, 230, 130))
            };
            draw(
                at(i as f32 - 1.0, 0.4 + 0.2 * j as f32, -1.0 - j as f32, 0.8),
                &p,
            );
        }
    }
    let water = ModelParams {
        water: Some(Water::DEFAULT),
        ..ModelParams::tinted(Color::rgba(60, 120, 160, 170))
    };
    draw(at(1.8, 0.1, 0.6, 1.4), &water);
    let verts = square();
    let leaf = DynamicMesh::new(&verts, &QUAD).textured(PANE);
    r.set_alpha_cutoff(Some(0.6));
    r.draw_mesh(&leaf, &at(-1.8, 0.5, 0.4, 1.0), &caster);
    r.set_alpha_cutoff(None);
    r.draw_billboard(PANE, Vec3::new(-0.6, 0.8, 0.8), &Default::default());
    r.fill_rect(
        Rect::new(8.0, 8.0, 60.0, 20.0),
        Color::rgba(250, 200, 90, 120),
    );
    r.draw_sprite(PANE, Vec2::new(90.0, 10.0), &SpriteParams::default());
    r.end_frame();
    (r.read_offscreen(), r.frame_times().pipelines)
}

fn kinds(blends: &[Option<LinearBlend>]) -> Vec<Kind> {
    let mut out = Vec::new();
    for msaa in [false, true] {
        for post in [false, true] {
            for &blend in blends {
                for (linear, marked) in [(false, false), (true, false), (true, true)] {
                    for (cpu, tier) in [(false, ShadowTier::Map), (true, ShadowTier::Planar)] {
                        out.push(Kind {
                            blend,
                            linear,
                            marked,
                            msaa,
                            post,
                            half: false,
                            cpu,
                            tier,
                        });
                    }
                }
            }
        }
    }
    out
}

/// What a renderer that was asked for nothing draws, and how many pipelines
/// it built in those frames. It is gone on return: see the top of the file.
fn cold(kinds: &[Kind], copies: bool) -> Option<(Vec<Vec<u8>>, u32)> {
    let mut r = headless()?;
    r.set_linear_blend_copies(copies);
    let mut built = 0;
    let pictures = kinds.iter().map(|&k| {
        let (picture, n) = frame(&mut r, k);
        built += n;
        picture
    });
    Some((pictures.collect(), built))
}

fn request(blend: LinearBlend) -> PrecompileRequest {
    PrecompileRequest::EVERYTHING
        .with_linear(LinearPasses::of(&LinearLight::DEFAULT).with_lamp_shadows())
        .with_linear_blend(blend)
}

/// The frames of `blends` after `blend` was asked for build nothing and are
/// a cold renderer's.
fn warmed(blend: LinearBlend, blends: &[Option<LinearBlend>], copies: bool) {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let kinds = kinds(blends);
    let Some((wants, built)) = cold(&kinds, copies) else {
        return;
    };
    assert!(
        built > 40,
        "a cold renderer builds them in its frames: {built}"
    );
    let Some(mut warm) = headless() else { return };
    warm.set_linear_blend_copies(copies);
    let s = warm.precompile(&request(blend).blocking());
    assert!(s.is_done() && s.total > 0, "{s:?}");
    assert_eq!(warm.precompile(&request(blend)).total, 0, "nothing left");
    warm.begin_frame(Color::BLACK);
    warm.end_frame();
    for (k, want) in kinds.into_iter().zip(wants) {
        let (got, n) = frame(&mut warm, k);
        assert_eq!(n, 0, "{k:?}: pipelines built in the frame");
        assert!(got == want, "{k:?}: another picture");
    }
}

#[test]
fn frames_of_a_warmed_linear_scene_build_nothing() {
    let all = Some(LinearBlend::ALL);
    warmed(LinearBlend::ALL, &[all, Some(SCENE), None], false);
}

/// Panels and text alone: under the post stack they go through copies.
#[test]
fn frames_of_a_warmed_linear_interface_build_nothing() {
    warmed(FLAT, &[Some(FLAT), None], false);
}

/// The route of a target that can't be seen as sRGB (WebGL2's).
#[test]
fn frames_of_a_warmed_copy_route_build_nothing() {
    warmed(FLAT, &[Some(FLAT)], true);
    warmed(LinearBlend::ALL, &[Some(LinearBlend::ALL)], true);
}

/// Only for who asks: a request without the blend, or with one that is off,
/// plans what it did.
#[test]
fn a_request_without_the_blend_is_the_old_one() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let lights = LinearPasses::of(&LinearLight::DEFAULT);
    let plain = PrecompileRequest::EVERYTHING.with_linear(lights);
    let total = |request: PrecompileRequest| {
        let mut r = headless()?;
        r.set_hw_tnl(true);
        let s = r.precompile(&request.blocking());
        Some((s.total, r.pipeline_counts().precompiled))
    };
    let Some(old) = total(plain) else { return };
    assert_eq!(total(plain.with_linear_blend(LinearBlend::OFF)), Some(old));
    let more = total(plain.with_linear_blend(SCENE)).unwrap();
    assert!(more.0 > old.0 && more.1 > old.1, "{more:?} over {old:?}");
    // The current settings only: no MSAA set, no HDR one.
    let current = PrecompileRequest::CURRENT.with_linear_blend(SCENE);
    let few = total(current).unwrap();
    assert!(few.0 < more.0 - old.0, "{few:?}");
}

/// A host asks for everything at the start; the game, for its own passes a
/// moment later. The second request returns at once with the first still
/// running, both end, and the frames build nothing.
#[test]
fn a_second_request_goes_behind_the_first() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless() else { return };
    r.set_precompile_threads(2);
    let gate = r.hold_precompile();
    let first = r.precompile(&PrecompileRequest::EVERYTHING);
    assert!(first.total > 0 && !first.is_done(), "{first:?}");
    let t0 = std::time::Instant::now();
    while r.precompile_in_flight() < 2 {
        assert!(t0.elapsed().as_secs() < 30, "the workers never came");
        std::thread::yield_now();
    }
    // (Every job of the first request waits at the gate: had the second one
    // finished it first, this would never return.)
    let both = r.precompile(&request(LinearBlend::ALL));
    assert_eq!(both.done, 0, "{both:?}");
    assert!(both.total > first.total, "{both:?} after {first:?}");
    assert_eq!(both.threads, 2, "the same workers go on");
    // Asked for once more, nothing is queued twice.
    let again = r.precompile(&request(LinearBlend::ALL));
    assert_eq!(again.total, both.total);
    gate.release();
    let t0 = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        r.begin_frame(Color::BLACK);
        r.end_frame();
        assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let done = r.precompile_status();
    // (A waiting request counts as one job until its turn plans it.)
    assert_eq!(done.done, done.total);
    assert!(done.total >= both.total, "{done:?} after {both:?}");
    for k in kinds(&[Some(LinearBlend::ALL)]) {
        assert_eq!(frame(&mut r, k).1, 0, "{k:?}: pipelines built in the frame");
    }
    assert_eq!(r.precompile(&request(LinearBlend::ALL)).total, 0);
}

/// The second request blocks: it returns with both done.
#[test]
fn a_blocking_request_ends_the_one_before_it() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless() else { return };
    let first = r.precompile(&PrecompileRequest::EVERYTHING);
    let both = r.precompile(&request(SCENE).blocking());
    assert!(both.is_done() && both.total > first.total, "{both:?}");
    // (Done says a worker that died is waited for no more: all is there.)
    assert_eq!(r.precompile(&request(SCENE)).total, 0);
    drop(r);
    // One with nothing of its own waits too.
    let Some(mut r) = headless() else { return };
    r.precompile(&request(SCENE));
    assert!(r.precompile(&request(SCENE).blocking()).is_done());
    assert_eq!(r.precompile_in_flight(), 0);
    assert_eq!(r.precompile(&request(SCENE)).total, 0);
}

/// A frame drawn while the queue runs takes what it needs from it.
#[test]
fn frames_during_the_queue_draw_the_same() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let kinds = kinds(&[Some(LinearBlend::ALL)]);
    let Some((wants, _)) = cold(&kinds, false) else {
        return;
    };
    let Some(mut busy) = headless() else { return };
    busy.precompile(&PrecompileRequest::CURRENT);
    busy.precompile(&request(LinearBlend::ALL));
    for (k, want) in kinds.into_iter().zip(wants) {
        assert!(frame(&mut busy, k).0 == want, "{k:?}: another picture");
    }
}

/// The blend and a precision in one request, the precision changed while its
/// passes are in the queue: the frames draw with the last one named, build
/// nothing and give a cold renderer's picture.
#[test]
fn the_blend_follows_a_precision_changed_in_the_queue() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let blend = LinearBlend::ALL;
    let of = |half: bool| -> Vec<Kind> {
        let kinds = kinds(&[Some(blend), None]);
        kinds.into_iter().map(|k| Kind { half, ..k }).collect()
    };
    let (Some((wides, _)), Some((halves, _))) = (cold(&of(false), false), cold(&of(true), false))
    else {
        return;
    };
    let Some(mut r) = headless() else { return };
    let (wide, half) = (ScenePrecision::Bits64, ScenePrecision::Bits32);
    r.set_precompile_threads(2);
    // Held as the first request's jobs, then as the second's.
    for (round, (first, last)) in [(wide, half), (half, wide), (wide, half)]
        .into_iter()
        .enumerate()
    {
        // (The last frames drew by the CPU path, which asks for no mesh pass.)
        r.set_hw_tnl(true);
        let gate = r.hold_precompile();
        r.precompile(&request(blend).with_precision(first));
        r.precompile(&request(blend).with_precision(last));
        gate.release();
        let s = r.precompile(&request(blend).with_precision(last).blocking());
        assert!(s.is_done(), "{s:?}");
        assert_eq!(r.precompile(&request(blend).with_precision(last)).total, 0);
        if round == 0 {
            // What the two workers held, and no second turn for it.
            let left = r.float_passes(first);
            assert!(left.len() <= 2, "{left:?} for the precision given up");
        }
        // (What the request itself built counts in the frame after it.)
        r.begin_frame(Color::BLACK);
        r.end_frame();
        let wants = if last == half { &halves } else { &wides };
        for (k, want) in of(last == half).into_iter().zip(wants) {
            let (got, n) = frame(&mut r, k);
            assert_eq!(n, 0, "{k:?}: pipelines built in the frame");
            assert!(got == *want, "{k:?}: another picture");
        }
    }
}

/// Workers that die with their jobs in hand hold nobody up: the frames build
/// what they need, and the next request gets its turn.
#[test]
fn a_worker_that_panics_holds_nobody_up() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let kinds = kinds(&[Some(LinearBlend::ALL)]);
    let Some((wants, _)) = cold(&kinds, false) else {
        return;
    };
    let Some(mut r) = headless() else { return };
    r.set_precompile_threads(4);
    let gate = r.hold_precompile();
    r.precompile(&request(LinearBlend::ALL));
    r.precompile(&PrecompileRequest::CURRENT.with_linear_blend(FLAT));
    let t0 = std::time::Instant::now();
    while r.precompile_in_flight() < 4 {
        assert!(t0.elapsed().as_secs() < 30, "the workers never came");
        std::thread::yield_now();
    }
    // The frame may already be waiting for one of their jobs.
    let crash = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        gate.crash();
    });
    for (k, want) in kinds.into_iter().zip(wants) {
        assert!(frame(&mut r, k).0 == want, "{k:?}");
    }
    crash.join().unwrap();
    let s = r.precompile(&request(LinearBlend::ALL).blocking());
    assert!(s.is_done(), "{s:?}");
    assert_eq!(r.precompile(&request(LinearBlend::ALL)).total, 0);
}
