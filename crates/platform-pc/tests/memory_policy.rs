//! What the renderer holds, and when (issue #287, ADR 0091): under the Web's
//! memory policy every picture is the PC's byte for byte, while meshes go up
//! with their first draw, unused targets go, and a mesh the GPU holds has no
//! copy on the CPU until something reads it. GPU-gated like the goldens.

use trino_asset_pipeline::rig::{Binding, chain};
use trino_asset_pipeline::{SkinBudget, model::SubmeshData};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Mesh};
use trino_core::shadow::{ShadowCast, ShadowPlane, ShadowSettings};
use trino_core::{
    AnimRef, ClipId, Color, DynVertex, DynamicMesh, Instance, Mat34, Material, ModelId,
    ModelParams, RenderTarget, Renderer, SpriteId, Transform3, Vec2, Vec3, Water,
};
use trino_platform_pc::renderer::MemoryPolicy;
use trino_platform_pc::{PcRenderer, SimProfile};

const SKIN: ModelId = ModelId(1);
const PARTS: ModelId = ModelId(2);
const FLOOR: ModelId = ModelId(3);
const UNSEEN: ModelId = ModelId(4);
const POST: ModelId = ModelId(5);
const WHITE: SpriteId = SpriteId(9);
const MODELS: [ModelId; 5] = [SKIN, PARTS, FLOOR, UNSEEN, POST];

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn plate(size: f32, y: f32, color: Color) -> Vec<u8> {
    let at = |x: f32, z: f32| {
        let up = Vec3::new(0.0, 1.0, 0.0);
        DynVertex {
            uv: Vec2::new(x, z),
            ..DynVertex::new(Vec3::new(x * size, y, z * size), up, color)
        }
    };
    let v = [at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)];
    let mesh = DynamicMesh::new(&v, &[0, 2, 1, 0, 3, 2]);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

fn baked(model: ModelId) -> Vec<u8> {
    let (joints, binding) = match model {
        SKIN => (20, Binding::Four),
        PARTS => (12, Binding::Two),
        FLOOR => return plate(6.0, 0.0, Color::rgb(90, 140, 90)),
        _ => (2, Binding::Rigid),
    };
    let mut data = chain(joints, 40, 10, 2.0, binding, 20);
    data.budget = Some(SkinBudget::WIDE);
    if model == PARTS {
        let (n, half) = (data.indices.len() as u32, data.indices.len() as u32 / 6 * 3);
        data.submeshes = [(0, half), (half, n - half)]
            .map(|(first_index, index_count)| SubmeshData {
                first_index,
                index_count,
                texture: None,
                material: (first_index > 0) as u32,
                name: None,
            })
            .to_vec();
    }
    data.encode().unwrap()
}

fn renderer(policy: MemoryPolicy) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_memory_policy(policy);
            r.set_internal_size(320, 180);
            r.set_hw_tnl(true);
            r.upload_sprite(WHITE, 4, 4, &[255; 64]);
            for m in MODELS {
                r.upload_mesh(m, baked(m));
            }
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn at(x: f32, z: f32) -> Mat34 {
    Transform3 {
        position: Vec3::new(x, 0.0, z),
        rotation: Vec3::new(0.0, 0.4, 0.0),
        scale: Vec3::ONE,
    }
    .matrix()
}

fn begin(r: &mut PcRenderer) {
    r.begin_frame(Color::rgb(30, 40, 60));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 2.2, -6.0),
        target: Vec3::new(0.0, 0.8, 0.0),
        fov_y: 55f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&DEFAULT_LIGHT);
}

fn end(r: &mut PcRenderer) -> Vec<u8> {
    r.end_frame();
    r.read_offscreen()
}

fn sway(t: f32) -> Option<AnimRef> {
    Some(AnimRef::new(ClipId::from_name("sway"), t))
}

/// Everything but [`UNSEEN`], posed at `t`; `shadow` casts from the skins.
fn scene(r: &mut PcRenderer, t: f32, shadow: ShadowCast) -> Vec<u8> {
    begin(r);
    if shadow.casts() {
        r.set_shadows(Some(&ShadowSettings::DEFAULT));
        r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    }
    let v = Material::VertexLit;
    r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, v, &ModelParams::DEFAULT);
    let posed = ModelParams {
        anim: sway(t),
        shadow,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(SKIN, &at(-1.5, 0.0), v, &posed);
    r.draw_model_matrix(PARTS, &at(0.0, 0.0), v, &posed);
    r.draw_model_matrix(PARTS, &at(0.8, 1.0), v, &posed.only_submesh(1));
    let copies = [1.6, 2.4].map(|x| Instance::new(at(x, 0.5)));
    r.draw_model_instances(POST, &copies, &ModelParams::DEFAULT);
    end(r)
}

#[test]
fn a_first_draw_and_a_kept_mesh_are_the_same_picture() {
    let _g = gpu();
    let (Some(mut keep), Some(mut save)) =
        (renderer(MemoryPolicy::KEEP), renderer(MemoryPolicy::SAVE))
    else {
        return;
    };
    assert!(keep.resident_mesh_bytes() > 0);
    assert_eq!(save.resident_mesh_bytes(), 0, "nothing was drawn yet");
    let want = scene(&mut keep, 0.3, ShadowCast::None);
    assert!(want == scene(&mut save, 0.3, ShadowCast::None));
    let t = save.frame_times();
    // The floor, the skin, the two parts, the post; not the unseen one.
    assert_eq!((t.mesh_uploads, t.meshes_waiting), (5, 0));
    assert_eq!(t.mesh_upload_bytes as u64, save.resident_mesh_bytes());
    assert!(save.resident_mesh_bytes() < keep.resident_mesh_bytes());
    assert_eq!(save.mesh_upload_burst().1, 5);
    // Once.
    assert!(want == scene(&mut save, 0.3, ShadowCast::None));
    assert_eq!(save.frame_times().mesh_uploads, 0);
}

#[test]
fn a_preload_or_a_budget_spreads_the_first_draws() {
    let _g = gpu();
    let (Some(mut keep), Some(mut save)) =
        (renderer(MemoryPolicy::KEEP), renderer(MemoryPolicy::SAVE))
    else {
        return;
    };
    let want = scene(&mut keep, 0.1, ShadowCast::None);
    // A budget of nothing: one mesh a frame, the others wait and are not drawn.
    save.set_mesh_upload_budget(Some(0));
    for left in (0..5).rev() {
        let got = scene(&mut save, 0.1, ShadowCast::None);
        let t = save.frame_times();
        assert_eq!(t.mesh_uploads, 1);
        assert_eq!(got == want, left == 0, "{left} to go");
        assert_eq!(t.meshes_waiting == 0, left == 0);
    }
    // Preloaded: the draws find every mesh there, budget or not.
    let Some(mut save) = renderer(MemoryPolicy::SAVE) else {
        return;
    };
    save.set_mesh_upload_budget(Some(0));
    for m in MODELS {
        trino_core::preload_model(&mut save, m);
    }
    assert_eq!(save.resident_mesh_bytes(), keep.resident_mesh_bytes());
    assert!(want == scene(&mut save, 0.1, ShadowCast::None));
    assert_eq!(save.frame_times().mesh_uploads, 0);
}

#[test]
fn targets_nobody_uses_are_not_made_or_let_go() {
    let _g = gpu();
    let policy = MemoryPolicy {
        idle_frames: Some(3),
        idle_targets: Some(3),
        ..MemoryPolicy::SAVE
    };
    let (Some(mut keep), Some(mut r)) = (renderer(MemoryPolicy::KEEP), renderer(policy)) else {
        return;
    };
    // The native profile: a picture and its depth (and 1x1 stand-ins), not the
    // N64 filter's third.
    let plain = r.video_memory().targets;
    assert!(MemoryPolicy::SAVE.idle_frames.is_some());
    assert!(plain < 320 * 180 * 8 + 64, "{plain}");
    let water = |r: &mut PcRenderer, wet: bool| {
        begin(r);
        let v = Material::VertexLit;
        r.draw_model_matrix(POST, &at(0.0, 0.0), v, &ModelParams::DEFAULT);
        r.set_water(0.5, &[]);
        let sheet = ModelParams {
            texture: Some(WHITE),
            water: Some(Water::default()),
            tint: Color::rgba(80, 120, 220, 150),
            ..ModelParams::DEFAULT
        };
        if wet {
            r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, v, &sheet);
        }
        end(r)
    };
    let want = water(&mut keep, true);
    assert!(
        want != water(&mut keep, false),
        "the water is in the picture"
    );
    assert!(want == water(&mut r, true), "the first water draw");
    // Its copy of the depth, for the one texel that stood in.
    assert_eq!(r.video_memory().targets, plain - 4 + 320 * 180 * 4);
    for _ in 0..5 {
        water(&mut r, false);
    }
    assert_eq!(r.video_memory().targets, plain, "dry for a while");
    assert!(want == water(&mut r, true), "wet again");

    // A render target, when the host says so: gone once nobody drew it or
    // showed it, back when drawn.
    let mirror = RenderTarget::new("targets/mirror", 64, 64);
    let shown = |r: &mut PcRenderer, draw: bool, show: bool| {
        r.begin_frame(Color::BLACK);
        if draw {
            assert!(r.begin_target(&mirror, Color::rgb(200, 30, 30)));
            r.end_target();
        }
        if show {
            r.draw_sprite(mirror.sprite, trino_core::Vec2::ZERO, &Default::default());
        }
        let img = end(r);
        [img[0], img[1], img[2]]
    };
    for _ in 0..6 {
        water(&mut r, false);
    }
    assert_eq!(shown(&mut r, true, true), [200, 30, 30]);
    let held = r.video_memory().targets;
    assert!(held > plain);
    for _ in 0..8 {
        assert_eq!(shown(&mut r, false, true), [200, 30, 30], "shown: kept");
    }
    for _ in 0..5 {
        shown(&mut r, false, false);
    }
    assert_eq!(r.video_memory().targets, plain);
    assert_eq!(shown(&mut r, true, true), [200, 30, 30]);
}

#[test]
fn smaller_targets_and_back_draw_the_same_picture() {
    let _g = gpu();
    let Some(mut r) = renderer(MemoryPolicy::SAVE) else {
        return;
    };
    let cast = ShadowCast::Mesh;
    let want = scene(&mut r, 0.2, cast);
    let full = r.video_memory().targets;
    // What a page does when the GPU refuses: let go, wait, make smaller ones.
    r.release_targets();
    assert!(r.video_memory().targets < full / 2, "still held");
    r.forget_gpu_meshes();
    r.set_memory_fit(0.5, 0.25);
    r.rebuild_targets();
    let small = scene(&mut r, 0.2, cast);
    assert!(r.video_memory().targets < full, "no smaller");
    let far = |a: &[u8], b: &[u8]| {
        a.iter()
            .zip(b)
            .filter(|(a, b)| a.abs_diff(**b) > 48)
            .count()
    };
    assert!(small != want && far(&small, &want) < want.len() / 20);
    r.set_memory_fit(1.0, 1.0);
    r.rebuild_targets();
    assert!(want == scene(&mut r, 0.2, cast));
    assert_eq!(r.video_memory().targets, full);
    // The 3D in targets of its own: they alone shrink, to a quarter.
    r.set_render_scale(0.8);
    assert!(r.scene_apart());
    let (own, size) = (r.video_memory().targets, r.scene_size());
    r.set_memory_fit(0.5, 1.0);
    r.rebuild_targets();
    assert_eq!(size, (256, 144));
    assert_eq!(r.scene_size(), (128, 72));
    // (Color and depth, 4 bytes each.)
    assert!(own - r.video_memory().targets >= 256 * 144 * 6, "{own}");
}

#[test]
fn a_mesh_the_gpu_holds_draws_without_its_copy() {
    let _g = gpu();
    let policy = MemoryPolicy {
        release_meshes: Some(2),
        ..MemoryPolicy::SAVE
    };
    let (Some(mut keep), Some(mut r)) = (renderer(MemoryPolicy::KEEP), renderer(policy)) else {
        return;
    };
    let bytes = |r: &PcRenderer| MODELS.map(|m| r.mesh_bytes(m));
    let full = bytes(&r);
    let frame = |r: &mut PcRenderer, t| scene(r, t, ShadowCast::None);
    // Not before the GPU was asked whether it had room for them.
    for _ in 0..5 {
        frame(&mut r, 0.0);
    }
    assert_eq!(bytes(&r), full);
    // An answer to a question from before they went up says nothing of them.
    r.memory_is_fine();
    frame(&mut r, 0.0);
    assert_eq!(bytes(&r), full);
    r.memory_asked();
    r.memory_is_fine();
    frame(&mut r, 0.0);
    let left = bytes(&r);
    for (i, m) in MODELS.into_iter().enumerate() {
        match m {
            UNSEEN => assert_eq!(left[i], full[i], "never drawn: the only copy"),
            FLOOR => assert_eq!(left[i], 0),
            _ => assert!(left[i] < full[i] / 2, "{m:?}: {} of {}", left[i], full[i]),
        }
    }
    let changes: i64 = r.take_mesh_changes().iter().map(|c| c.1).sum();
    let (was, is): (usize, usize) = (full.iter().sum(), left.iter().sum());
    assert_eq!(changes, is as i64 - was as i64);

    // Every pose, the submeshes and the copies: the same pictures.
    for k in 0..8 {
        let t = k as f32 * 0.13;
        assert!(frame(&mut keep, t) == frame(&mut r, t), "at {t}");
    }
    // What reads no vertex still answers.
    let world = at(1.0, 2.0);
    for m in [SKIN, PARTS] {
        for anim in [None, sway(0.4)] {
            let of = |r: &PcRenderer| r.joint_world(m, 5, anim, &world).unwrap();
            assert_eq!(of(&keep), of(&r));
        }
    }
    assert!(r.take_wanted_meshes().is_empty());
    // The GPU refuses something later: these stay, there is no other copy.
    r.forget_gpu_meshes();
    assert!(frame(&mut keep, 0.5) == frame(&mut r, 0.5));

    // A reader: not there, asked for, back for good.
    assert!(!r.inspect_model(SKIN, &mut |_| panic!("no vertices to look at")));
    assert_eq!(r.take_wanted_meshes(), [SKIN]);
    assert!(r.take_wanted_meshes().is_empty(), "told once");
    r.refill_mesh(SKIN, baked(SKIN));
    assert_eq!(r.mesh_bytes(SKIN), full[0]);
    let mut seen = 0;
    assert!(r.inspect_model(SKIN, &mut |m| seen = m.position(3).x.is_finite() as u32));
    assert_eq!(seen, 1);
    // A shadow is one, and so is a draw the GPU path doesn't take.
    scene(&mut r, 0.5, ShadowCast::Mesh);
    assert_eq!(r.take_wanted_meshes(), [PARTS]);
    r.refill_mesh(PARTS, baked(PARTS));
    assert!(
        scene(&mut keep, 0.5, ShadowCast::Mesh) == scene(&mut r, 0.5, ShadowCast::Mesh),
        "the shadow after the refill"
    );
    r.set_hw_tnl(false);
    keep.set_hw_tnl(false);
    frame(&mut r, 0.5);
    assert_eq!(r.frame_times().meshes_waiting, 3, "the floor, the copies");
    let mut wanted = r.take_wanted_meshes();
    wanted.sort_by_key(|m| m.0);
    assert_eq!(wanted, [FLOOR, POST]);
    for m in wanted {
        r.refill_mesh(m, baked(m));
    }
    assert!(
        frame(&mut keep, 0.5) == frame(&mut r, 0.5),
        "on the CPU path"
    );
    r.set_hw_tnl(true);
    for _ in 0..8 {
        r.memory_asked();
        r.memory_is_fine();
        frame(&mut r, 0.5);
    }
    assert_eq!(bytes(&r), full, "read once: kept");
}

/// A page asks once, soon after a mesh went up, and then nothing new is
/// allocated: the copy goes when its time comes, without another question.
#[test]
fn one_answer_is_enough_for_a_copy_to_go() {
    let _g = gpu();
    let policy = MemoryPolicy {
        release_meshes: Some(4),
        ..MemoryPolicy::SAVE
    };
    let Some(mut r) = renderer(policy) else {
        return;
    };
    let full = r.mesh_bytes(FLOOR);
    scene(&mut r, 0.0, ShadowCast::None);
    r.memory_asked();
    r.memory_is_fine();
    for _ in 0..3 {
        scene(&mut r, 0.0, ShadowCast::None);
        assert_eq!(r.mesh_bytes(FLOOR), full);
    }
    scene(&mut r, 0.0, ShadowCast::None);
    assert_eq!(r.mesh_bytes(FLOOR), 0);
}

/// The contract of `trino_core::target`: a target keeps its picture until it
/// is drawn again, however long nobody shows it. A portrait drawn once, a
/// level of play, and the portrait shown again.
#[test]
fn a_target_drawn_once_is_there_for_as_long_as_it_takes() {
    let _g = gpu();
    let Some(mut r) = renderer(MemoryPolicy::SAVE) else {
        return;
    };
    let portrait = RenderTarget::new("targets/portrait", 32, 32);
    r.begin_frame(Color::BLACK);
    assert!(r.begin_target(&portrait, Color::rgb(200, 30, 30)));
    r.end_target();
    r.end_frame();
    let limit = MemoryPolicy::SAVE.idle_frames.unwrap();
    for _ in 0..limit + 10 {
        r.begin_frame(Color::BLACK);
        r.end_frame();
    }
    r.begin_frame(Color::BLACK);
    r.draw_sprite(portrait.sprite, Vec2::ZERO, &Default::default());
    assert_eq!(end(&mut r)[..3], [200, 30, 30]);
}

/// Water inside a render target takes the stand-in for the screen's copy of
/// the depth, through every way the screen's targets are made again.
#[test]
fn water_in_a_target_outlives_a_new_size() {
    let _g = gpu();
    for msaa in [false, true] {
        let (Some(mut keep), Some(mut r)) =
            (renderer(MemoryPolicy::KEEP), renderer(MemoryPolicy::SAVE))
        else {
            return;
        };
        let pond = RenderTarget::new("targets/pond", 64, 64);
        let picture = |r: &mut PcRenderer, screen: bool| {
            r.begin_frame(Color::rgb(30, 40, 60));
            r.set_light(&DEFAULT_LIGHT);
            r.set_water(0.5, &[]);
            let camera = Camera3 {
                eye: Vec3::new(0.0, 2.2, -6.0),
                target: Vec3::new(0.0, 0.8, 0.0),
                fov_y: 55f32.to_radians(),
                ..Camera3::DEFAULT
            };
            let sheet = ModelParams {
                texture: Some(WHITE),
                water: Some(Water::default()),
                tint: Color::rgba(80, 120, 220, 150),
                ..ModelParams::DEFAULT
            };
            let v = Material::VertexLit;
            assert!(r.begin_target(&pond, Color::rgb(200, 30, 30)));
            r.set_camera(&camera);
            r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, v, &sheet);
            r.end_target();
            r.set_camera(&camera);
            if screen {
                r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, v, &sheet);
            }
            r.end_frame();
            r.read_target(&pond).unwrap()
        };
        for r in [&mut keep, &mut r] {
            r.set_msaa(msaa);
        }
        let want = picture(&mut keep, false);
        assert!(
            want[..4] != want[32 * 64 * 4 + 32 * 4..][..4],
            "water shows"
        );
        // A new size, a new scale, the targets let go of and made again; with
        // the screen's own copy held and without.
        for screen in [false, true] {
            assert!(want == picture(&mut r, screen), "first, msaa {msaa}");
            r.set_internal_size(200, 120);
            assert!(want == picture(&mut r, screen), "a size, msaa {msaa}");
            r.set_render_scale(0.5);
            assert!(want == picture(&mut r, screen), "a scale, msaa {msaa}");
            r.release_targets();
            r.rebuild_targets();
            assert!(want == picture(&mut r, screen), "again, msaa {msaa}");
            r.set_render_scale(1.0);
        }
    }
}

/// A mesh read again whose group leaves before anyone heard of it: whoever
/// counts the copies took off what they knew of, and hears of no more.
#[test]
fn a_mesh_that_left_tells_of_no_change() {
    let _g = gpu();
    let policy = MemoryPolicy {
        release_meshes: Some(1),
        ..MemoryPolicy::SAVE
    };
    let Some(mut r) = renderer(policy) else {
        return;
    };
    let mut counted: i64 = MODELS.iter().map(|m| r.mesh_bytes(*m) as i64).sum();
    for _ in 0..4 {
        scene(&mut r, 0.0, ShadowCast::None);
        r.memory_asked();
        r.memory_is_fine();
    }
    assert_eq!(r.mesh_bytes(FLOOR), 0);
    counted += r.take_mesh_changes().iter().map(|c| c.1).sum::<i64>();
    assert_eq!(counted, r.mesh_copies() as i64);
    let known = r.mesh_bytes(SKIN) as i64;
    r.refill_mesh(SKIN, baked(SKIN));
    r.refill_mesh(FLOOR, baked(FLOOR));
    r.remove_mesh(SKIN);
    counted -= known;
    counted += r.take_mesh_changes().iter().map(|c| c.1).sum::<i64>();
    assert_eq!(counted, r.mesh_copies() as i64);
}

/// After a refusal the game's own textures are not known to be there: they read
/// as not held, and the next write makes them anew.
#[test]
fn a_texture_the_gpu_may_have_refused_is_written_again() {
    use trino_core::{TextureImage, TextureWrite};
    let _g = gpu();
    let Some(mut r) = renderer(MemoryPolicy::SAVE) else {
        return;
    };
    let id = SpriteId(78);
    let image = TextureImage {
        width: 2,
        height: 2,
        rgba: &[255; 16],
    };
    assert_eq!(r.write_texture(id, &image, 3), Ok(TextureWrite::Uploaded));
    r.begin_frame(Color::BLACK);
    end(&mut r);
    assert_eq!(r.texture_version(id), Some(3));
    r.doubt_runtime_textures();
    assert_eq!(r.texture_version(id), None);
    assert_eq!(r.write_texture(id, &image, 3), Ok(TextureWrite::Uploaded));
    assert_eq!(r.texture_version(id), Some(3));
    r.begin_frame(Color::BLACK);
    r.draw_sprite(id, Vec2::ZERO, &Default::default());
    assert_eq!(end(&mut r)[..3], [255; 3]);
}

/// The peak sees what no end of a frame does: a load let go of before anything
/// was drawn, and the old targets beside the new ones.
#[test]
fn the_peak_is_the_most_held_and_not_the_last_frames() {
    let _g = gpu();
    let (Some(mut keep), Some(mut save)) =
        (renderer(MemoryPolicy::KEEP), renderer(MemoryPolicy::SAVE))
    else {
        return;
    };
    // (More than the renderer's start had held.)
    let (big, side) = (SpriteId(77), 1024);
    let bytes = u64::from(side * side * 4);
    for r in [&mut keep, &mut save] {
        r.set_internal_size(800, 450);
        r.end_frame();
        let before = r.video_memory().total();
        r.upload_sprite(big, side, side, &vec![255; bytes as usize]);
        r.remove_sprite(big);
        r.end_frame();
        let peak = r.video_memory_peak();
        assert!(peak.total() >= before + bytes, "{peak:?}, {before} before");
        assert!(r.video_memory().total() <= before);
    }
    let sizes = |w: u64, h: u64| w * h * 8;
    keep.set_internal_size(1600, 900);
    save.set_internal_size(1600, 900);
    let both = sizes(1600, 900) + sizes(800, 450);
    let (keep, save) = (keep.video_memory_peak(), save.video_memory_peak());
    assert!(keep.targets >= both, "both sets: {keep:?}");
    assert!(save.targets < both, "one after the other: {save:?}");
    assert!(save.targets >= sizes(1600, 900));
}

/// The passes of the other precision, the layer of what is drawn once per
/// pixel and the sky tables are let go of and counted like the rest.
#[test]
fn every_target_of_the_float_scene_goes_and_comes_back() {
    use trino_core::lit::{LinearLight, Reflection, SkyTable};
    use trino_core::shadow::ShadowTier;
    use trino_core::{Bloom, PostSettings, ScenePrecision};
    let _g = gpu();
    let Some(mut r) = renderer(MemoryPolicy::SAVE) else {
        return;
    };
    // (Both kinds of day: one that goes from blue to white, one green.)
    let skies = [Vec3::new(0.2, 0.4, 1.0), Vec3::new(0.1, 0.9, 0.2)]
        .map(|c| SkyTable::bake(&|y| c * (0.5 + 0.5 * y)));
    let frame = |r: &mut PcRenderer, precision, sky: usize| {
        begin(r);
        r.set_post(Some(&PostSettings {
            precision,
            bloom: Some(Bloom::default()),
            ..PostSettings::DEFAULT
        }));
        // (Drawn once per pixel at 32 bits: a layer.)
        r.set_shadows(Some(&ShadowSettings {
            tier_max: ShadowTier::Planar,
            ..ShadowSettings::DEFAULT
        }));
        r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
        let sky_table = r.push_sky(&skies[sky]);
        r.set_linear_light(Some(&LinearLight {
            sky_table,
            reflection: Reflection {
                strength: 1.0,
                ..Reflection::default()
            },
            ..LinearLight::DEFAULT
        }));
        let v = Material::VertexLit;
        let metal = ModelParams {
            metal: 255,
            gloss: 200,
            shadow: ShadowCast::Mesh,
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, v, &ModelParams::DEFAULT);
        r.draw_model_matrix(SKIN, &at(0.0, 0.0), v, &metal);
        end(r)
    };
    use ScenePrecision::{Bits32, Bits64};
    let small = r.video_memory().targets;
    let other = frame(&mut r, Bits64, 1);
    let want = [Bits64, Bits32].map(|p| frame(&mut r, p, 0));
    assert!(want[0] != other, "the sky shows");
    assert!(r.scene_memory().layer > 0 && r.scene_memory().chain > 0);
    // The table alone is more than this after everything was let go of.
    let table = 8 * (SkyTable::HEIGHTS * SkyTable::ROUGHNESSES) as u64;
    assert!(r.video_memory().targets > small + table);
    r.release_targets();
    // (The renderer's own two stay counted; the passes have their stand-ins.)
    let left = r.video_memory().targets;
    assert!(left <= small + 64, "{left} left, {small} at the start");
    r.rebuild_targets();
    // (The post stack's own scene is made with the rest: two colors' worth.)
    r.set_post(None);
    r.begin_frame(Color::BLACK);
    r.end_frame();
    assert!(r.video_memory().targets <= small + 64);
    for (p, want) in [Bits32, Bits64].into_iter().zip([&want[1], &want[0]]) {
        assert!(*want == frame(&mut r, p, 0), "{p:?} after a release");
    }
}

/// A painted copy (issue #372) drawn for the first time once the vertices are
/// let go of waits for them: it never shows unpainted.
#[test]
fn a_painted_draw_of_a_released_mesh_waits_for_its_vertices() {
    let _g = gpu();
    let policy = MemoryPolicy {
        release_meshes: Some(2),
        ..MemoryPolicy::SAVE
    };
    let Some(mut r) = renderer(policy) else {
        return;
    };
    for _ in 0..5 {
        scene(&mut r, 0.0, ShadowCast::None);
    }
    r.memory_asked();
    r.memory_is_fine();
    scene(&mut r, 0.0, ShadowCast::None);
    assert_eq!(r.mesh_bytes(FLOOR), 0, "released");

    let vertices = Mesh::from_tmdl(&baked(FLOOR)).unwrap().colors().len();
    let dirt = vec![[0, 255, 255, 0]; vertices];
    let mask = trino_asset_pipeline::paint::mask_blob(FLOOR, &dirt);
    assert!(r.upload_mask(7, &mask));
    let draw = |r: &mut PcRenderer| {
        begin(r);
        r.set_draw_mask(Some(7));
        let v = Material::VertexLit;
        r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, v, &ModelParams::DEFAULT);
        r.set_draw_mask(None);
        end(r)
    };
    let waiting = draw(&mut r);
    assert_eq!(r.frame_times().meshes_waiting, 1);
    assert_eq!(r.take_wanted_meshes(), [FLOOR]);
    r.refill_mesh(FLOOR, baked(FLOOR));
    assert!(draw(&mut r) != waiting, "painted, once it is there");
}
