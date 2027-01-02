//! Issue #374, ADR 0130 §8: the plants the PC renderer keeps on the GPU and
//! thins there draw what plant by plant draws. Each test compares the same
//! frame with [`PcRenderer::set_kept_plants`] on and off.
//!
//! [`PcRenderer::set_kept_plants`]: trino_platform_pc::PcRenderer::set_kept_plants

#[path = "common/palette_data.rs"]
mod palette_data;

use std::path::PathBuf;

use trino_asset_pipeline::primitive::{Pivot, Primitive, Shape};
use trino_core::foliage::{
    Foliage, FoliageView, TFOL_MAGIC, TFOL_VERSION, pack_plant, pack_species,
};
use trino_core::lit::LinearLight;
use trino_core::render3d::{Camera3, Light, Mesh};
use trino_core::{
    Color, LocalLight, Mat34, Material, ModelId, ModelParams, RenderTarget, Renderer, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const CONE: ModelId = ModelId(1);
const ROBOT: ModelId = ModelId(2);
const SKY: Color = Color::rgb(20, 30, 60);
const MIRROR: RenderTarget = RenderTarget::new("targets/plants", 160, 90);

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn cone() -> Vec<u8> {
    let cone = Primitive {
        shape: Shape::Cone {
            radius: 0.3,
            height: 0.8,
        },
        color: [90, 200, 80, 255],
        pivot: Pivot::Bottom,
        segments: 6,
        ..Primitive::default()
    };
    cone.build().encode().unwrap()
}

fn renderer() -> Option<PcRenderer> {
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return None;
        }
    };
    r.set_internal_size(480, 270);
    r.set_hw_tnl(true);
    r.upload_mesh(CONE, cone());
    let robot = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/shared/models/showcase/robot.glb");
    let opts = trino_asset_pipeline::model::ModelOptions {
        anim_fps: 20.0,
        ..Default::default()
    };
    r.upload_mesh(
        ROBOT,
        trino_asset_pipeline::model::bake_model(&robot, &opts).unwrap_or_else(|e| panic!("{e}")),
    );
    Some(r)
}

/// A plant: where its root is and its rank.
type Root = (Vec3, u8);

/// A `TFOL` blob of one species of `model`: a patch per list, and in each a
/// run per list of roots.
fn blob(model: ModelId, patches: &[&[&[Root]]]) -> Vec<u8> {
    let runs: usize = patches.iter().map(|p| p.len()).sum();
    let plants: usize = patches.iter().flat_map(|p| p.iter()).map(|r| r.len()).sum();
    let mut b = TFOL_MAGIC.to_vec();
    b.extend(TFOL_VERSION.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    for n in [patches.len(), runs, plants] {
        b.extend((n as u32).to_le_bytes());
    }
    b.extend(8.0f32.to_le_bytes());
    b.extend(pack_species(model.0, 0.0, 1.2, false));
    let mut bounds = Vec::new();
    let mut first = 0u32;
    for (i, patch) in patches.iter().enumerate() {
        let mut roots = patch.iter().flat_map(|r| r.iter()).map(|r| r.0);
        let start = roots.next().unwrap();
        let (min, max) = roots.fold((start, start), |(a, z), p| {
            (
                Vec3::new(a.x.min(p.x), a.y.min(p.y), a.z.min(p.z)),
                Vec3::new(z.x.max(p.x), z.y.max(p.y), z.z.max(p.z)),
            )
        });
        bounds.push((min, max));
        for v in [i as i32, 0] {
            b.extend(v.to_le_bytes());
        }
        for v in [min.x, min.y, min.z, max.x, max.y, max.z] {
            b.extend(v.to_le_bytes());
        }
        for v in [first, patch.len() as u32] {
            b.extend(v.to_le_bytes());
        }
        first += patch.len() as u32;
    }
    let mut at = 0u32;
    for run in patches.iter().flat_map(|p| p.iter()) {
        b.extend([0, 0, 0, 0]);
        for v in [at, run.len() as u32] {
            b.extend(v.to_le_bytes());
        }
        at += run.len() as u32;
    }
    for (patch, bounds) in patches.iter().zip(bounds) {
        for run in patch.iter() {
            let mut run = run.to_vec();
            run.sort_by_key(|p| p.1);
            for (pos, rank) in run {
                let up = Vec3::new(0.0, 1.0, 0.0);
                b.extend(pack_plant(bounds, pos, up, 0, 1.0, [255; 3], rank));
            }
        }
    }
    Foliage::parse(&b).expect("a good blob");
    b
}

/// `nx` by `nz` plants a metre apart from (`x`, `z`), their ranks spread.
fn grid(x: f32, z: f32, nx: u32, nz: u32) -> Vec<Root> {
    (0..nx * nz)
        .map(|k| {
            let pos = Vec3::new(x + (k % nx) as f32, 0.0, z + (k / nx) as f32);
            (pos, (k * 97 % 256) as u8)
        })
        .collect()
}

fn camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 11.0, -6.0),
        target: Vec3::new(0.0, 0.0, 6.0),
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

fn light(x: f32) -> Light {
    Light {
        dir: Vec3::new(x, -0.8, 0.3).normalized(),
        ..Light::DEFAULT
    }
}

/// The view that thins nothing.
fn whole() -> FoliageView {
    FoliageView {
        near: 500.0,
        far: 1000.0,
        ..FoliageView::new(camera().eye)
    }
}

/// One frame of `foliage` under `view`, after `setup`.
fn frame(
    r: &mut PcRenderer,
    foliage: &[u8],
    view: &FoliageView,
    setup: impl Fn(&mut PcRenderer),
) -> Vec<u8> {
    r.begin_frame(SKY);
    r.set_camera(&camera());
    r.set_light(&light(0.4));
    setup(r);
    Foliage::parse(foliage).unwrap().draw(r, view);
    r.end_frame();
    r.read_offscreen()
}

/// Channels of `a` and `b` more than 2 apart: at most the odd pixel of an
/// edge, as the two paths round a view position differently.
#[track_caller]
fn assert_same(a: &[u8], b: &[u8], what: &str) {
    let off = a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 2).count();
    assert!(off <= a.len() / 20_000, "{what}: {off} channels off");
}

/// Channels that are not the sky.
fn drawn(a: &[u8]) -> usize {
    let sky = [SKY.r, SKY.g, SKY.b];
    a.chunks(4).filter(|p| p[..3] != sky).count()
}

/// The frame with kept plants and how many were kept; it is the frame of
/// plant by plant.
#[track_caller]
fn both(
    r: &mut PcRenderer,
    foliage: &[u8],
    view: &FoliageView,
    setup: impl Fn(&mut PcRenderer),
    what: &str,
) -> (Vec<u8>, u32) {
    r.set_kept_plants(true);
    let kept = frame(r, foliage, view, &setup);
    let count = r.frame_times().kept_plants;
    r.set_kept_plants(false);
    let copies = frame(r, foliage, view, &setup);
    r.set_kept_plants(true);
    assert!(drawn(&copies) > 300, "{what}: nothing to see");
    assert_same(&kept, &copies, what);
    (kept, count)
}

#[test]
fn a_kept_plant_is_thinned_as_the_view_thins_it() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let roots = grid(-6.0, -1.0, 13, 16);
    let foliage = blob(CONE, &[&[&roots]]);
    let (all, _) = both(&mut r, &foliage, &whole(), |_| {}, "whole");
    let view = FoliageView {
        near: 10.0,
        far: 22.0,
        thin: 0.2,
        density: 0.7,
        ..whole()
    };
    let (thinned, kept) = both(&mut r, &foliage, &view, |_| {}, "thinned");
    assert!(kept > 100, "{kept} kept");
    assert!(drawn(&thinned) * 5 < drawn(&all) * 4, "nothing thinned");
    // And against the CPU's transform, vertex for vertex.
    tnl_oracle::compare(&mut r, |r| frame(r, &foliage, &view, |_| {}))
        .expect("the GPU path")
        .assert_within("thinned");
}

#[test]
fn plants_are_thinned_from_the_views_eye() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let roots = grid(-6.0, -1.0, 13, 16);
    let foliage = blob(CONE, &[&[&roots]]);
    // Around a player far in front of the camera.
    let view = FoliageView {
        eye: Vec3::new(0.0, 0.0, 14.0),
        near: 4.0,
        far: 12.0,
        ..whole()
    };
    let (_, kept) = both(&mut r, &foliage, &view, |_| {}, "a player's eye");
    assert!(kept > 0);
}

#[test]
fn a_plant_with_a_skeleton_is_drawn() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let roots = grid(-2.0, 3.0, 5, 3);
    let foliage = blob(ROBOT, &[&[&roots]]);
    let (_, kept) = both(&mut r, &foliage, &whole(), |_| {}, "a skeleton");
    assert_eq!(kept, 0, "a skeleton is posed from what a kept plant lacks");
}

#[test]
fn a_lamp_takes_only_the_runs_it_reaches() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let (near, far) = (grid(-3.0, 0.0, 7, 3), grid(-3.0, 12.0, 7, 3));
    let foliage = blob(CONE, &[&[&near], &[&far]]);
    let lamp = LocalLight::point(Vec3::new(0.0, 1.5, 1.0), Color::rgb(255, 120, 40), 3.0);
    for linear in [false, true] {
        let setup = move |r: &mut PcRenderer, lit: bool| {
            r.set_linear_light(linear.then_some(&LinearLight::DEFAULT));
            if lit {
                r.set_local_lights(&[lamp]);
            }
        };
        let (dark, all) = both(&mut r, &foliage, &whole(), |r| setup(r, false), "no lamp");
        assert_eq!(all, 42, "linear {linear}");
        let (lit, kept) = both(&mut r, &foliage, &whole(), |r| setup(r, true), "a lamp");
        assert_eq!(kept, 21, "linear {linear}: the far patch stays kept");
        assert_ne!(lit, dark, "the lamp lights nothing");
    }
}

#[test]
fn a_run_drawn_under_two_states_is_written_once_for_each() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let roots = grid(-3.0, 1.0, 7, 5);
    let foliage = blob(CONE, &[&[&roots]]);
    // Twice on the screen under two suns (the first wins each pixel), and
    // once in a render target, where nothing receives shadows.
    let twice = |r: &mut PcRenderer| {
        r.begin_frame(SKY);
        r.set_linear_light(Some(&LinearLight::DEFAULT));
        r.set_camera(&camera());
        r.set_light(&light(0.4));
        assert!(r.begin_target(&MIRROR, SKY));
        r.set_camera(&camera());
        Foliage::parse(&foliage).unwrap().draw(r, &whole());
        r.end_target();
        r.set_camera(&camera());
        Foliage::parse(&foliage).unwrap().draw(r, &whole());
        r.set_light(&light(-0.9));
        Foliage::parse(&foliage).unwrap().draw(r, &whole());
        r.end_frame();
        r.read_offscreen()
    };
    let first = twice(&mut r);
    assert!(r.frame_times().plant_upload_bytes > 0);
    let second = twice(&mut r);
    assert_eq!(r.frame_times().plant_upload_bytes, 0, "written again");
    assert_eq!(r.frame_times().kept_plants, 3 * 35);
    r.set_kept_plants(false);
    let copies = twice(&mut r);
    assert!(drawn(&copies) > 300);
    assert_same(&first, &copies, "first frame");
    assert_same(&second, &copies, "second frame");
}

#[test]
fn kept_plants_are_video_memory_within_the_upload_budget() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let patches: Vec<Vec<Root>> = (0..4).map(|i| grid(-3.0, i as f32 * 3.0, 7, 3)).collect();
    let foliage = blob(
        CONE,
        &[
            &[&patches[0]],
            &[&patches[1]],
            &[&patches[2]],
            &[&patches[3]],
        ],
    );
    let meshes = r.video_memory().meshes;
    r.set_kept_plants(false);
    let copies = frame(&mut r, &foliage, &whole(), |_| {});
    r.set_kept_plants(true);
    // One byte a frame: the first upload of a frame always goes, no other.
    r.set_mesh_upload_budget(Some(1));
    let mut written = 0;
    for k in 1..=4 {
        let shot = frame(&mut r, &foliage, &whole(), |_| {});
        let t = r.frame_times();
        assert_eq!(t.kept_plants, 21 * k, "frame {k}");
        assert_eq!(t.mesh_upload_bytes, t.plant_upload_bytes);
        assert_eq!((t.mesh_uploads, t.meshes_waiting), (1, 0), "frame {k}");
        written += u64::from(t.plant_upload_bytes);
        assert_same(&shot, &copies, "within the budget");
    }
    assert_eq!(r.video_memory().meshes, meshes + written);
}

#[test]
fn plants_take_at_most_half_of_the_upload_budget() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let patches: Vec<Vec<Root>> = (0..4).map(|i| grid(-3.0, i as f32 * 3.0, 7, 3)).collect();
    let foliage = blob(
        CONE,
        &[
            &[&patches[0]],
            &[&patches[1]],
            &[&patches[2]],
            &[&patches[3]],
        ],
    );
    // A budget of one byte lets one run up: its size.
    r.set_mesh_upload_budget(Some(1));
    frame(&mut r, &foliage, &whole(), |_| {});
    let run = r.frame_times().plant_upload_bytes;
    assert!(run > 0);
    // Room for the three runs left, were plants to take it all.
    r.set_mesh_upload_budget(Some(4 * run));
    frame(&mut r, &foliage, &whole(), |_| {});
    let t = r.frame_times();
    assert_eq!(t.plant_upload_bytes, 2 * run);
    assert_eq!(t.kept_plants, 3 * 21);
}

#[test]
fn a_run_the_gpu_may_have_refused_is_written_again() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let roots = grid(-3.0, 1.0, 7, 5);
    let foliage = blob(CONE, &[&[&roots]]);
    // The cone itself goes up before the plants do.
    r.begin_frame(SKY);
    r.set_camera(&camera());
    r.draw_model_matrix(
        CONE,
        &Mat34::IDENTITY,
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    r.end_frame();
    let buffers = r.mesh_buffers_created();
    let first = frame(&mut r, &foliage, &whole(), |_| {});
    let bytes = r.frame_times().plant_upload_bytes;
    assert!(bytes > 0);
    assert!(
        r.mesh_buffers_created() > buffers,
        "the host never asks whether the GPU had room"
    );
    r.forget_gpu_meshes();
    let again = frame(&mut r, &foliage, &whole(), |_| {});
    assert_eq!(
        r.frame_times().plant_upload_bytes,
        bytes,
        "not written again"
    );
    assert_eq!(first, again);
}

#[test]
fn plants_drawn_with_a_painted_mask_set_leave_no_ghost() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let vertices = Mesh::from_tmdl(&cone()).unwrap().colors().len();
    // All dirt: the mask recolors the cone, so its draws go to the CPU.
    let mask = trino_asset_pipeline::paint::mask_blob(CONE, &vec![[0, 255, 255, 0]; vertices]);
    assert!(r.upload_mask(9, &mask));
    let roots = grid(-3.0, 1.0, 7, 5);
    let foliage = blob(CONE, &[&[&roots]]);
    let setup = |r: &mut PcRenderer| r.set_draw_mask(Some(9));
    let (_, kept) = both(&mut r, &foliage, &whole(), setup, "a painted bush");
    assert_eq!(kept, 0, "a painted plant is drawn one by one");
}

#[test]
fn every_run_of_a_species_in_a_patch_is_drawn() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let (a, b) = (grid(-3.0, 1.0, 7, 2), grid(-3.0, 6.0, 7, 2));
    let foliage = blob(CONE, &[&[&a, &b]]);
    r.begin_frame(SKY);
    r.set_camera(&camera());
    assert_eq!(Foliage::parse(&foliage).unwrap().draw(&mut r, &whole()), 28);
    r.end_frame();
    assert_eq!(r.frame_times().kept_plants, 28);
}

/// A palette that can't shade a plant (no light set left) gives it its
/// surfaces' mean color, which a kept plant's own tint would replace: such a
/// species is drawn plant by plant.
#[test]
fn a_plant_whose_palette_finds_no_light_set_keeps_its_color() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    const LEAF: ModelId = ModelId(3);
    palette_data::upload(&mut r);
    r.upload_mesh(LEAF, palette_data::mesh([0, 0, 0]));
    let roots = grid(-3.0, 1.0, 7, 5);
    let foliage = blob(LEAF, &[&[&roots]]);
    // Shaded, the species is kept.
    let (_, kept) = both(&mut r, &foliage, &whole(), |_| {}, "shaded");
    assert_eq!(kept, 35);
    // Every light state taken, by draws beyond the plants.
    let spent = |r: &mut PcRenderer| {
        let turn = trino_core::math3d::Quat::IDENTITY;
        let behind = Mat34::from_trs(Vec3::new(0.0, 0.0, 14.0), turn, Vec3::new(1.0, 1.0, 1.0));
        for i in 0..600 {
            r.set_light(&Light {
                ambient: i as f32 / 600.0,
                ..Light::DEFAULT
            });
            r.draw_model_matrix(LEAF, &behind, Material::VertexLit, &ModelParams::DEFAULT);
        }
        r.set_light(&light(0.4));
    };
    let (_, kept) = both(&mut r, &foliage, &whole(), spent, "no light set left");
    assert!(r.frame_times().light_refused > 0, "no set ran out");
    assert_eq!(kept, 0);
}
