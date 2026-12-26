//! What the renderer holds, and when (issue #287, ADR 0091): under the Web's
//! memory policy every picture is the PC's byte for byte, while meshes go up
//! with their first draw, unused targets go, and a mesh the GPU holds has no
//! copy on the CPU until something reads it. GPU-gated like the goldens.

use trino_asset_pipeline::rig::{Binding, chain};
use trino_asset_pipeline::{SkinBudget, model::SubmeshData};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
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

    // A render target: gone once nobody drew it or showed it, back when drawn.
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
