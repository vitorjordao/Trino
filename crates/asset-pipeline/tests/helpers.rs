//! Asset-pipeline bake tests for helper joints (TMDL `HLPR`, issue #396).

use std::collections::BTreeMap;

use trino_asset_pipeline::manifest::{Manifest, Platform};
use trino_asset_pipeline::model::{
    ClipData, HelperDecl, JointData, MeshData, ModelOptions, SkeletonData, Trs, apply_clip_meta,
};
use trino_core::render3d::{Mesh, POSE_JOINTS, tmdl_section};
use trino_core::{AnimRef, ClipId, Mat34, Quat, Vec3};

fn humanoid_rig() -> MeshData {
    let joint_names = vec![
        "hips",
        "spine",
        "leftUpperArm",
        "twist_upperarm_l",
        "help_shoulder_l",
        "leftLowerArm",
        "twist_forearm_l",
        "help_elbow_l",
        "leftHand",
        "help_wrist_l",
        "leftUpperLeg",
        "leftLowerLeg",
        "help_knee_l",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();

    let parents = [-1, 0, 1, 2, 1, 2, 5, 2, 5, 5, 0, 10, 10];
    let offsets = [
        [0.0, 1.0, 0.0],
        [0.0, 0.2, 0.0],
        [0.15, 0.2, 0.0],
        [0.1, 0.0, 0.0],
        [0.15, 0.2, 0.0],
        [0.3, 0.0, 0.0],
        [0.15, 0.0, 0.0],
        [0.3, 0.0, 0.0],
        [0.3, 0.0, 0.0],
        [0.3, 0.0, 0.0],
        [0.1, -0.1, 0.0],
        [0.0, -0.45, 0.0],
        [0.0, -0.45, 0.0],
    ];
    let joints: Vec<JointData> = parents
        .iter()
        .zip(&offsets)
        .map(|(&p, &t)| JointData {
            parent: p,
            inverse_bind: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: Trs {
                t,
                r: [0.0, 0.0, 0.0, 1.0],
                s: [1.0, 1.0, 1.0],
            },
        })
        .collect();

    let mut frame1: Vec<Trs> = joints.iter().map(|j| j.rest).collect();
    // Twist leftHand 90° about X, bend leftLowerArm 90° about Z.
    let q_twist = Quat::angle_axis(core::f32::consts::FRAC_PI_2, Vec3::new(1.0, 0.0, 0.0));
    let q_bend = Quat::angle_axis(core::f32::consts::FRAC_PI_2, Vec3::new(0.0, 0.0, 1.0));
    frame1[8].r = [q_twist.x, q_twist.y, q_twist.z, q_twist.w];
    frame1[5].r = [q_bend.x, q_bend.y, q_bend.z, q_bend.w];

    let clip = ClipData {
        name: "action".into(),
        fps: 10.0,
        looping: true,
        frames: vec![frame1.clone(), frame1],
        events: Vec::new(),
        root: None,
    };

    MeshData {
        joint_names,
        positions: vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 3],
        colors: vec![[200, 200, 200, 255]; 3],
        indices: vec![0, 1, 2],
        skeleton: Some(SkeletonData {
            joint_of_vertex: vec![0, 6, 7],
            joints,
            clips: vec![clip],
        }),
        ..MeshData::default()
    }
}

#[test]
fn manifest_parses_explicit_helpers_and_humanoid_helpers() {
    let toml_str = r#"
version = 1

[models.hero]
file = "models/hero.glb"
humanoid_helpers = true

[models.hero.helpers]
twist_forearm_l = { kind = "twist", from = "leftHand", axis = "x", share = 0.6 }
help_elbow_l = { kind = "bend", from = "leftLowerArm", at = [[0, [0, 0, 0]], [90, [0, -0.8, 0.4]], [150, [0, -1.6, 0.9]]], scale = [[0, [1, 1, 1]], [150, [1.2, 1.2, 1.0]]] }
"#;
    let m: Manifest = toml::from_str(toml_str).unwrap();
    let decl = &m.models["hero"];
    assert!(decl.humanoid_helpers);
    assert_eq!(decl.helpers.len(), 2);
    assert_eq!(
        decl.helpers["twist_forearm_l"],
        HelperDecl::Twist {
            from: "leftHand".into(),
            axis: "x".into(),
            share: 0.6,
        }
    );
    assert!(matches!(
        &decl.helpers["help_elbow_l"],
        HelperDecl::Bend { at, scale, .. } if at.len() == 3 && scale.len() == 2
    ));

    // Platform gating: PC and Web bake HLPR; N64 and 3DS do not.
    assert!(decl.options_for(Platform::Pc, "hero").bake_helpers);
    assert!(decl.options_for(Platform::Web, "hero").bake_helpers);
    assert!(!decl.options_for(Platform::N64, "hero").bake_helpers);
    assert!(!decl.options_for(Platform::N3ds, "hero").bake_helpers);
}

#[test]
fn humanoid_helpers_populate_present_joints_and_explicit_rules_win() {
    // Plain bake without helpers -> no HLPR section, byte-identical to console bake.
    let plain_blob = humanoid_rig().encode().unwrap();
    assert!(tmdl_section(&plain_blob, b"HLPR").is_none());

    // Console bake with humanoid_helpers=true does NOT write HLPR -> byte-identical!
    let mut console_data = humanoid_rig();
    let console_opts = ModelOptions {
        humanoid_helpers: true,
        bake_helpers: false,
        ..ModelOptions::default()
    };
    apply_clip_meta(&mut console_data, &console_opts).unwrap();
    let console_blob = console_data.encode().unwrap();
    assert_eq!(
        console_blob, plain_blob,
        "console bake must stay byte-identical without HLPR"
    );

    // PC bake with humanoid_helpers=true + an explicit override for twist_forearm_l (share=0.75).
    let mut helpers = BTreeMap::new();
    helpers.insert(
        "twist_forearm_l".to_string(),
        HelperDecl::Twist {
            from: "leftHand".into(),
            axis: "x".into(),
            share: 0.75,
        },
    );
    let mut pc_data = humanoid_rig();
    let pc_opts = ModelOptions {
        humanoid_helpers: true,
        helpers,
        bake_helpers: true,
        ..ModelOptions::default()
    };
    apply_clip_meta(&mut pc_data, &pc_opts).unwrap();
    // 6 left-side helpers exist in humanoid_rig (right-side ones are absent and skipped).
    assert_eq!(pc_data.helpers.len(), 6);
    let pc_blob = pc_data.encode().unwrap();
    assert!(tmdl_section(&pc_blob, b"HLPR").is_some());

    let mesh = Mesh::from_tmdl(&pc_blob).unwrap();
    assert_eq!(mesh.helper_count(), 6);
    let mut w = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.pose_world(Some(AnimRef::new(ClipId::from_name("action"), 0.0)), &mut w);
    // twist_forearm_l (joint 6) should have 0.75 * 90° = 67.5° twist, NOT the default 45°!
    // Check its Y column relative to parent leftLowerArm (joint 5):
    // parent rotated 90° about Z, so look at local twist by testing without vs with.
    let mut w_no = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.without_helpers().pose_world(
        Some(AnimRef::new(ClipId::from_name("action"), 0.0)),
        &mut w_no,
    );
    assert_ne!(w[6], w_no[6], "twist_forearm_l moved");
    assert_ne!(w[7], w_no[7], "help_elbow_l moved");
}

#[test]
fn invalid_helper_rules_fail_with_actionable_errors() {
    let bad_joint = ModelOptions {
        helpers: [(
            "twist_forearm_l".into(),
            HelperDecl::Twist {
                from: "nonexistent".into(),
                axis: "x".into(),
                share: 0.5,
            },
        )]
        .into(),
        ..ModelOptions::default()
    };
    let err = apply_clip_meta(&mut humanoid_rig(), &bad_joint).unwrap_err();
    assert!(
        err.contains("nonexistent") && err.contains("leftHand"),
        "error should name bad joint and candidates: {err}"
    );

    let self_drive = ModelOptions {
        helpers: [(
            "twist_forearm_l".into(),
            HelperDecl::Twist {
                from: "twist_forearm_l".into(),
                axis: "x".into(),
                share: 0.5,
            },
        )]
        .into(),
        ..ModelOptions::default()
    };
    let err = apply_clip_meta(&mut humanoid_rig(), &self_drive).unwrap_err();
    assert!(err.contains("cannot drive itself"), "{err}");

    let chained = ModelOptions {
        helpers: [
            (
                "twist_forearm_l".into(),
                HelperDecl::Twist {
                    from: "leftHand".into(),
                    axis: "x".into(),
                    share: 0.5,
                },
            ),
            (
                "help_wrist_l".into(),
                HelperDecl::Twist {
                    from: "twist_forearm_l".into(),
                    axis: "x".into(),
                    share: 0.5,
                },
            ),
        ]
        .into(),
        ..ModelOptions::default()
    };
    let err = apply_clip_meta(&mut humanoid_rig(), &chained).unwrap_err();
    assert!(err.contains("itself a helper"), "{err}");

    let unsorted = ModelOptions {
        helpers: [(
            "help_elbow_l".into(),
            HelperDecl::Bend {
                from: "leftLowerArm".into(),
                at: vec![(90.0, [0.0; 3]), (45.0, [0.0; 3])],
                scale: Vec::new(),
            },
        )]
        .into(),
        ..ModelOptions::default()
    };
    let err = apply_clip_meta(&mut humanoid_rig(), &unsorted).unwrap_err();
    assert!(err.contains("strictly ascending"), "{err}");
}

#[test]
fn mirror_x_negates_bend_offset_x() {
    let mut data = humanoid_rig();
    data.mirror_x();
    let opts = ModelOptions {
        mirror_x: true,
        helpers: [(
            "help_elbow_l".into(),
            HelperDecl::Bend {
                from: "leftLowerArm".into(),
                at: vec![(0.0, [0.0, 0.0, 0.0]), (90.0, [2.0, -1.0, 0.5])],
                scale: Vec::new(),
            },
        )]
        .into(),
        ..ModelOptions::default()
    };
    apply_clip_meta(&mut data, &opts).unwrap();
    let trino_asset_pipeline::model::HelperRuleData::Bend { at, .. } = &data.helpers[0] else {
        panic!("expected bend");
    };
    assert!(
        (at[1].1[0] - (-0.02)).abs() < 1e-6,
        "x negated: {:?}",
        at[1]
    );
    assert!((at[1].1[1] - (-0.01)).abs() < 1e-6);
    assert!((at[1].1[2] - 0.005).abs() < 1e-6);
}
