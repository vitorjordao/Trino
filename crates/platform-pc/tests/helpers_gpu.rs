//! GPU vs CPU T&L oracle test for a model with helper joints (TMDL `HLPR`,
//! issue #396, ADR 0114): both paths evaluate the same `HLPR` rules and
//! produce matching pixels, distinct from the same model without helpers.

use trino_asset_pipeline::model::{
    ClipData, HelperRuleData, JointData, MeshData, SkeletonData, Trs,
};
use trino_core::anim::helpers::TwistAxis;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    AnimRef, ClipId, Color, Material, ModelId, ModelParams, Quat, Renderer, Transform3, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const HELPER_MODEL: ModelId = ModelId(0x3960_0001);
const PLAIN_MODEL: ModelId = ModelId(0x3960_0002);

fn build_helper_tube(with_helpers: bool) -> Vec<u8> {
    let radius = 0.25f32;
    let rings = 5usize;
    let sides = 16usize;
    let mut data = MeshData::default();
    let mut j0 = Vec::new();
    for r in 0..rings {
        let x = -0.6 + r as f32 * 0.3;
        let (primary, blend) = match r {
            0 => (0u8, [0u8, 0u8]),
            1 => (0, [1, 128]),
            2 => (1, [0, 0]),
            3 => (1, [2, 128]),
            _ => (2, [0, 0]),
        };
        for s in 0..sides {
            let a = s as f32 / sides as f32 * std::f32::consts::TAU;
            data.positions.push([x, radius * a.cos(), radius * a.sin()]);
            data.normals.push([0.0, a.cos(), a.sin()]);
            let shade = 140 + ((r + s) % 3) as u8 * 35;
            data.colors.push([shade, 175, 220, 255]);
            j0.push(primary);
            data.blend.push(blend);
        }
    }
    for r in 0..rings - 1 {
        for s in 0..sides {
            let a = (r * sides + s) as u32;
            let b = (r * sides + (s + 1) % sides) as u32;
            let c = ((r + 1) * sides + s) as u32;
            let d = ((r + 1) * sides + (s + 1) % sides) as u32;
            data.indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    let joints = vec![
        JointData {
            parent: -1,
            inverse_bind: [
                [1.0, 0.0, 0.0, 0.6],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: Trs {
                t: [-0.6, 0.0, 0.0],
                r: [0.0, 0.0, 0.0, 1.0],
                s: [1.0, 1.0, 1.0],
            },
        },
        JointData {
            parent: 0,
            inverse_bind: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: Trs {
                t: [0.6, 0.0, 0.0],
                r: [0.0, 0.0, 0.0, 1.0],
                s: [1.0, 1.0, 1.0],
            },
        },
        JointData {
            parent: 0,
            inverse_bind: [
                [1.0, 0.0, 0.0, -0.6],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: Trs {
                t: [1.2, 0.0, 0.0],
                r: [0.0, 0.0, 0.0, 1.0],
                s: [1.0, 1.0, 1.0],
            },
        },
    ];
    let q = Quat::angle_axis(std::f32::consts::FRAC_PI_2, Vec3::new(1.0, 0.0, 0.0));
    let frame = vec![
        joints[0].rest,
        joints[1].rest,
        Trs {
            t: joints[2].rest.t,
            r: [q.x, q.y, q.z, q.w],
            s: [1.0, 1.0, 1.0],
        },
    ];
    data.skeleton = Some(SkeletonData {
        joint_of_vertex: j0,
        joints,
        clips: vec![ClipData {
            name: "twist".into(),
            fps: 10.0,
            looping: true,
            frames: vec![frame.clone(), frame],
            events: Vec::new(),
            root: None,
        }],
    });
    if with_helpers {
        data.helpers = vec![HelperRuleData::Twist {
            target: 1,
            from: 2,
            axis: TwistAxis::X,
            share: 0.5,
        }];
    }
    data.encode().unwrap()
}

#[test]
fn helper_model_matches_on_gpu_and_cpu_tnl() {
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(320, 180);
            r.set_hw_tnl(true);
            r
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
    };
    r.upload_mesh(HELPER_MODEL, build_helper_tube(true));
    r.upload_mesh(PLAIN_MODEL, build_helper_tube(false));

    let cam = Camera3 {
        eye: Vec3::new(0.0, 0.4, -2.2),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    };
    let anim = Some(AnimRef::new(ClipId::from_name("twist"), 0.0));

    let draw_one = |r: &mut PcRenderer, id: ModelId| -> Vec<u8> {
        r.begin_frame(Color::rgb(20, 24, 32));
        r.set_camera(&cam);
        r.set_light(&DEFAULT_LIGHT);
        r.draw_model(
            id,
            &Transform3::default(),
            Material::VertexLit,
            &ModelParams {
                anim,
                ..ModelParams::DEFAULT
            },
        );
        r.end_frame();
        r.read_offscreen()
    };

    let diff = tnl_oracle::compare(&mut r, |r| draw_one(r, HELPER_MODEL))
        .expect("native profile has GPU path");
    diff.assert_within("helpers_twist");
    assert_eq!(diff.gpu_draws, 1, "helper model took the GPU T&L path");

    // Sanity check: the picture with helpers genuinely differs from without.
    r.set_hw_tnl(true);
    let with_h = draw_one(&mut r, HELPER_MODEL);
    let without_h = draw_one(&mut r, PLAIN_MODEL);
    let changed = with_h
        .as_chunks::<4>()
        .0
        .iter()
        .zip(without_h.as_chunks::<4>().0.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed > 50,
        "helper model must visibly differ from plain model (only {changed} pixels changed)"
    );
}
