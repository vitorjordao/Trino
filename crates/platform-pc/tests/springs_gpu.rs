//! `Renderer::pose_springs` on the PC backend (issue #399, ADR 0114):
//! - Native profile moves all chains and matches on GPU and CPU T&L;
//! - 3DS profile moves up to `Caps::max_spring_chains` (2 base, 4 expanded);
//! - N64 profile leaves `anim` untouched (`max_spring_chains == 0`).

use trino_asset_pipeline::model::{JointData, MeshData, SkeletonData, Trs};
use trino_asset_pipeline::springs::{ChainData, SpringData};
use trino_core::anim::Springs;
use trino_core::anim::springs::SpringCollider;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, POSE_JOINTS};
use trino_core::{
    Color, HwTier, Mat34, Material, ModelId, ModelParams, Renderer, Transform3, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const SPRING_MODEL: ModelId = ModelId(0x3990_0001);

/// A root with three hanging chains of 2 joints each, a sphere collider on the
/// root, and one visible quad per chain tip so pixels change when a chain
/// swings.
fn build_spring_model() -> Vec<u8> {
    let mut data = MeshData::default();
    let mut j0 = Vec::new();
    let mut joints = vec![JointData {
        parent: -1,
        inverse_bind: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
        rest: Trs {
            t: [0.0, 0.4, 0.0],
            r: [0.0, 0.0, 0.0, 1.0],
            s: [1.0, 1.0, 1.0],
        },
    }];

    let mut chains = Vec::new();
    let colors = [[220, 90, 90, 255], [90, 220, 110, 255], [90, 140, 230, 255]];
    for (ci, color) in colors.iter().enumerate() {
        let x = (ci as f32 - 1.0) * 0.45;
        let a = joints.len() as u8;
        joints.push(JointData {
            parent: 0,
            inverse_bind: [
                [1.0, 0.0, 0.0, -x],
                [0.0, 1.0, 0.0, -0.4],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: Trs {
                t: [x, 0.0, 0.0],
                r: [0.0, 0.0, 0.0, 1.0],
                s: [1.0, 1.0, 1.0],
            },
        });
        let b = joints.len() as u8;
        joints.push(JointData {
            parent: a as i32,
            inverse_bind: [
                [1.0, 0.0, 0.0, -x],
                [0.0, 1.0, 0.0, -0.1],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: Trs {
                t: [0.0, -0.3, 0.0],
                r: [0.0, 0.0, 0.0, 1.0],
                s: [1.0, 1.0, 1.0],
            },
        });
        // A small hanging ribbon hanging from joint `b`.
        let base = data.positions.len() as u32;
        let w = 0.08f32;
        let verts = [
            [x - w, 0.1, 0.0],
            [x + w, 0.1, 0.0],
            [x + w, -0.2, 0.0],
            [x - w, -0.2, 0.0],
        ];
        for v in verts {
            data.positions.push(v);
            data.normals.push([0.0, 0.0, -1.0]);
            data.colors.push(*color);
            j0.push(b);
        }
        data.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);

        chains.push(ChainData {
            mask: 1,
            stiffness: 0.4,
            gravity: 0.2,
            drag: 0.25,
            radius: 0.02,
            follow: 0.0,
            joints: vec![
                (a, Vec3::new(0.0, -1.0, 0.0), 0.3),
                (b, Vec3::new(0.0, -1.0, 0.0), 0.3),
            ],
        });
    }

    data.skeleton = Some(SkeletonData {
        joint_of_vertex: j0,
        joints,
        clips: Vec::new(),
    });
    data.springs = Some(SpringData {
        colliders: vec![SpringCollider::Sphere {
            joint: 0,
            offset: Vec3::new(0.0, -0.2, 0.35),
            radius: 0.1,
        }],
        chains,
    });
    data.encode().unwrap()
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

#[test]
fn pose_springs_draws_identically_on_gpu_and_cpu_and_moves_pixels() {
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(320, 180);
    r.set_hw_tnl(true);
    r.upload_mesh(SPRING_MODEL, build_spring_model());

    let cam = Camera3 {
        eye: Vec3::new(0.0, 0.1, -2.0),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    };
    let mut springs = Springs::<8>::new();
    springs.wind = Vec3::new(3.0, 0.0, 0.0);

    // Warm up the springs for 30 frames so the ribbons clearly swing to the side.
    for _ in 0..30 {
        r.begin_frame(Color::rgb(18, 22, 30));
        let _ = r.pose_springs(
            SPRING_MODEL,
            None,
            &Mat34::IDENTITY,
            &mut springs,
            1.0 / 60.0,
        );
        r.end_frame();
    }
    let snapshot = springs;

    let draw_sprung = |r: &mut PcRenderer| -> Vec<u8> {
        let mut s = snapshot;
        r.begin_frame(Color::rgb(18, 22, 30));
        r.set_camera(&cam);
        r.set_light(&DEFAULT_LIGHT);
        let anim = r.pose_springs(SPRING_MODEL, None, &Mat34::IDENTITY, &mut s, 1.0 / 60.0);
        assert!(anim.is_some(), "native profile returns a joint pose");
        r.draw_model(
            SPRING_MODEL,
            &Transform3::default(),
            Material::VertexLit,
            &ModelParams {
                anim,
                double_sided: true,
                ..ModelParams::DEFAULT
            },
        );
        r.end_frame();
        r.read_offscreen()
    };

    let diff = tnl_oracle::compare(&mut r, draw_sprung).expect("native profile has GPU path");
    diff.assert_within("springs_pose");
    assert_eq!(diff.gpu_draws, 1, "spring-posed model took GPU T&L");

    // Weight 0 leaves `anim` unchanged and renders the rest pose.
    r.set_hw_tnl(true);
    let with_s = draw_sprung(&mut r);
    r.begin_frame(Color::rgb(18, 22, 30));
    r.set_camera(&cam);
    r.set_light(&DEFAULT_LIGHT);
    let mut off = snapshot;
    off.weight = 0.0;
    assert_eq!(
        r.pose_springs(SPRING_MODEL, None, &Mat34::IDENTITY, &mut off, 1.0 / 60.0),
        None
    );
    r.draw_model(
        SPRING_MODEL,
        &Transform3::default(),
        Material::VertexLit,
        &ModelParams {
            double_sided: true,
            ..ModelParams::DEFAULT
        },
    );
    r.end_frame();
    let at_rest = r.read_offscreen();

    let changed = with_s
        .as_chunks::<4>()
        .0
        .iter()
        .zip(at_rest.as_chunks::<4>().0.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed > 40,
        "springs should visibly displace the ribbons ({changed} px)"
    );
}

#[test]
fn pose_springs_respects_platform_chain_caps() {
    let tmdl = build_spring_model();

    // N64: max_spring_chains == 0 -> returns `anim` unchanged.
    let Some(mut n64) = headless(SimProfile::N64) else {
        return;
    };
    n64.upload_mesh(SPRING_MODEL, tmdl.clone());
    let mut s = Springs::<8>::new();
    s.wind = Vec3::new(3.0, 0.0, 0.0);
    n64.begin_frame(Color::BLACK);
    assert_eq!(
        n64.pose_springs(SPRING_MODEL, None, &Mat34::IDENTITY, &mut s, 1.0 / 60.0),
        None
    );
    n64.end_frame();

    // 3DS Base (2 chains) vs 3DS Expanded (4 chains).
    for (tier, moved_chains) in [(HwTier::Base, 2usize), (HwTier::Expanded, 3usize)] {
        let Some(mut r) = headless(SimProfile::N3ds) else {
            return;
        };
        r.set_hw_tier(tier);
        r.upload_mesh(SPRING_MODEL, tmdl.clone());
        let mut s = Springs::<8>::new();
        s.wind = Vec3::new(3.0, 0.0, 0.0);
        let mut posed = [Mat34::IDENTITY; POSE_JOINTS];
        let mut count = 0;
        for _ in 0..30 {
            r.begin_frame(Color::BLACK);
            let anim = r
                .pose_springs(SPRING_MODEL, None, &Mat34::IDENTITY, &mut s, 1.0 / 60.0)
                .expect("3DS supports springs");
            count = r.pose_joints(SPRING_MODEL, &anim, &mut posed);
            r.end_frame();
        }
        assert_eq!(count, 7);
        // Tip joints are 2, 4, 6 (rest x = -0.45, 0.0, +0.45).
        let rest_x = [-0.45f32, 0.0, 0.45];
        for (ci, &rx) in rest_x.iter().enumerate() {
            let tip = 2 + ci * 2;
            let dx = (posed[tip].m[0][3] - rx).abs();
            if ci < moved_chains {
                assert!(dx > 0.02, "{tier:?} chain {ci} should move (dx={dx})");
            } else {
                assert!(
                    dx < 1e-4,
                    "{tier:?} chain {ci} should stay at rest (dx={dx})"
                );
            }
        }
    }
}
