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
        [0.0, 0.1, 0.0],
        [0.15, 0.2, 0.0],
        [0.0, 0.3, 0.0],
        [0.0, 0.15, 0.0],
        [0.0, 0.3, 0.0],
        [0.0, 0.3, 0.0],
        [0.0, 0.3, 0.0],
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
    // Twist leftHand 90° about its bone (Y), bend leftLowerArm 90° about X.
    let q_twist = Quat::angle_axis(core::f32::consts::FRAC_PI_2, Vec3::new(0.0, 1.0, 0.0));
    let q_bend = Quat::angle_axis(core::f32::consts::FRAC_PI_2, Vec3::new(1.0, 0.0, 0.0));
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
            axis: "y".into(),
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
    // The forearm's helper turned by the explicit 0.75 of 90 degrees, not by
    // the ready-made half: measured between its Z axis with and without.
    let mut w_no = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.without_helpers().pose_world(
        Some(AnimRef::new(ClipId::from_name("action"), 0.0)),
        &mut w_no,
    );
    let z = |m: &Mat34| Vec3::new(m.m[0][2], m.m[1][2], m.m[2][2]);
    let turned = z(&w[6]).dot(z(&w_no[6])).acos().to_degrees();
    assert!((turned - 67.5).abs() < 0.1, "turned {turned} degrees");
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

/// The ready-made rules in the standard skeleton's axes (`+Y` along the bone,
/// a turn about `+X` bends it toward `+Z`): each knows a twist from a bend,
/// and moves an elbow and a knee out of the angle, on both sides.
#[test]
fn ready_made_rules_follow_the_standard_axes() {
    use trino_asset_pipeline::model::humanoid_helper_rules;
    // For each rule: `limb` -> `from` (one bone up), the helper on `limb`.
    let posed = |helper: &str, from: &str, turn: Quat| -> (Mat34, Mat34) {
        let on_from = helper.starts_with("twist_upperarm");
        let joint = |parent, y| JointData {
            parent,
            inverse_bind: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: Trs {
                t: [0.0, y, 0.0],
                r: [0.0, 0.0, 0.0, 1.0],
                s: [1.0; 3],
            },
        };
        let joints = vec![joint(-1, 0.0), joint(0, 0.3), joint(on_from as i32, 0.3)];
        let mut frame: Vec<Trs> = joints.iter().map(|j| j.rest).collect();
        frame[1].r = [turn.x, turn.y, turn.z, turn.w];
        let mut data = MeshData {
            joint_names: vec!["limb".into(), from.into(), helper.into()],
            positions: vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            colors: vec![[200, 200, 200, 255]; 3],
            indices: vec![0, 1, 2],
            skeleton: Some(SkeletonData {
                joint_of_vertex: vec![0, 1, 2],
                joints,
                clips: vec![ClipData {
                    name: "c".into(),
                    fps: 10.0,
                    looping: true,
                    frames: vec![frame.clone(), frame],
                    events: Vec::new(),
                    root: None,
                }],
            }),
            ..MeshData::default()
        };
        let opts = ModelOptions {
            humanoid_helpers: true,
            ..ModelOptions::default()
        };
        apply_clip_meta(&mut data, &opts).unwrap();
        assert_eq!(data.helpers.len(), 1, "{helper}");
        let blob = data.encode().unwrap();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let anim = Some(AnimRef::new(ClipId::from_name("c"), 0.0));
        let mut on = [Mat34::IDENTITY; POSE_JOINTS];
        let mut off = on;
        mesh.pose_world(anim, &mut on);
        mesh.without_helpers().pose_world(anim, &mut off);
        (on[2], off[2])
    };
    let (x, y) = (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
    let far = |a: &Mat34, b: &Mat34| {
        a.m.as_flattened()
            .iter()
            .zip(b.m.as_flattened())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max)
    };
    let mut seen = 0;
    for (helper, decl) in humanoid_helper_rules() {
        let from = decl.from_joint();
        let twisted = posed(helper, from, Quat::angle_axis(1.2, y));
        let bent = posed(helper, from, Quat::angle_axis(2.0, x));
        if helper.starts_with("twist_") {
            assert!(
                far(&twisted.0, &twisted.1) > 0.3,
                "{helper} ignores a twist"
            );
            assert!(
                far(&bent.0, &bent.1) < 1e-4,
                "{helper} takes a bend for a twist"
            );
        } else {
            assert!(far(&bent.0, &bent.1) > 0.003, "{helper} ignores a bend");
        }
        if helper.starts_with("help_elbow") || helper.starts_with("help_knee") {
            // Out of the angle: away from where both bones run.
            let moved = Vec3::new(
                bent.0.m[0][3] - bent.1.m[0][3],
                bent.0.m[1][3] - bent.1.m[1][3],
                bent.0.m[2][3] - bent.1.m[2][3],
            );
            let (sin, cos) = 2.0f32.sin_cos();
            let out = Vec3::new(0.0, 1.0 - cos, -sin);
            let along = moved.dot(out) / (moved.dot(moved) * out.dot(out)).sqrt();
            assert!(
                along > 0.95,
                "{helper} moves {moved:?}, {along} along {out:?}"
            );
        }
        seen += 1;
    }
    assert_eq!(seen, 12);
}

/// Issue #396: the `body_tools` base body (tier `full`, `smooth4`, `rig_tools`
/// weights, left arm + full humanoid skeleton in `fixtures/base_body_elbow.glb`)
/// baked twice — with `humanoid_helpers` and without — and measured through
/// `trino_asset_pipeline::bend` against #393's default `BendLimits`:
/// - At 60, 90, 120, 130, 150 deg, `humanoid_helpers` strictly raises elbow
///   width and area ratios without adding folded triangles (0 folds at 60/90).
/// - At 120 deg (floor 0.50), the helper keeps #393's default width limit
///   (0.590 >= 0.50) and beats the unhelped bake (0.566; the base body's
///   slightly deeper 0.0375x0.040 m elbow section keeps 120 deg just above 0.50
///   even unhelped).
/// - At 130 deg (floor 0.42), the unhelped bake crosses under #393's default
///   0.50 width limit and fails (`width under 0.50`), while the shipped
///   `humanoid_helpers` rule keeps it above 0.50.
#[test]
fn base_body_elbow_keeps_width_limit_with_humanoid_helpers() {
    use std::path::Path;
    use trino_asset_pipeline::SkinBudget;
    use trino_asset_pipeline::bend::{
        BendInput, BendLimits, BendMode, BendOptions, MotionKind, RomAxis, RomJointRange, RomSpec,
        analyze,
    };

    let glb = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base_body_elbow.glb");
    let bake = |helpers: bool| {
        let opts = ModelOptions {
            smooth: true,
            weights: 4,
            mirror_x: true,
            humanoid_helpers: helpers,
            bake_helpers: helpers,
            budget: SkinBudget::of(Platform::Pc),
            ..ModelOptions::default()
        };
        BendInput::bake(&glb, &opts).unwrap()
    };
    let without = bake(false);
    let with = bake(true);

    let measure = |input: &BendInput, deg: f32| {
        let bend_opts = BendOptions {
            mode: BendMode::RangeOnly,
            rom_steps: 1,
            rom: RomSpec {
                version: 1,
                joints: vec![RomJointRange {
                    joint: "leftLowerArm".into(),
                    axis: RomAxis::Hinge,
                    min_deg: 0.0,
                    max_deg: deg,
                    kind: MotionKind::Bend,
                }],
                combos: Vec::new(),
            },
            ..BendOptions::default()
        };
        let rep = analyze(input, &bend_opts).unwrap();
        rep.joints.into_iter().next().unwrap()
    };

    let defaults = BendLimits::default();

    for deg in [60.0f32, 90.0, 120.0, 130.0, 150.0] {
        let j_off = measure(&without, deg);
        let j_on = measure(&with, deg);
        let (w_off, w_on) = (j_off.width_ratio.unwrap(), j_on.width_ratio.unwrap());
        let (a_off, a_on) = (j_off.area_ratio.unwrap(), j_on.area_ratio.unwrap());
        assert!(
            w_on > w_off && a_on > a_off,
            "{deg} deg: helper must increase width/area (off w={w_off:.3} a={a_off:.3}, on w={w_on:.3} a={a_on:.3})"
        );
        assert!(
            j_on.flipped_tris <= j_off.flipped_tris,
            "{deg} deg: helper must not introduce folded triangles (off={}, on={})",
            j_off.flipped_tris,
            j_on.flipped_tris
        );
        if deg <= 90.0 {
            assert_eq!(j_on.flipped_tris, 0, "{deg} deg must have no folded tris");
        }
    }

    // 120 deg: with helper keeps #393's default width/area limits and improves over unhelped.
    let e120_off = measure(&without, 120.0);
    let e120_on = measure(&with, 120.0);
    assert!(
        e120_on.width_ratio.unwrap() >= defaults.min_width_ratio,
        "120 deg with helper width={:?} < {}",
        e120_on.width_ratio,
        defaults.min_width_ratio
    );
    assert!(
        e120_on.area_ratio.unwrap() >= defaults.min_area_ratio,
        "120 deg with helper area={:?} < {}",
        e120_on.area_ratio,
        defaults.min_area_ratio
    );
    assert!(
        e120_on.width_ratio.unwrap() > e120_off.width_ratio.unwrap() + 0.02,
        "120 deg helper gain too small: on={:?} off={:?}",
        e120_on.width_ratio,
        e120_off.width_ratio
    );

    // 130 deg (past cos(theta/2) = 0.50): fails #393's default width limit without
    // `humanoid_helpers`, passes it with `humanoid_helpers`.
    let e130_off = measure(&without, 130.0);
    let e130_on = measure(&with, 130.0);
    assert!(
        e130_off.width_ratio.unwrap() < defaults.min_width_ratio
            && e130_off.failures.iter().any(|f| f.contains("width under")),
        "130 deg without helper must fail width limit: w={:?} fails={:?}",
        e130_off.width_ratio,
        e130_off.failures
    );
    assert!(
        e130_on.width_ratio.unwrap() >= defaults.min_width_ratio
            && !e130_on.failures.iter().any(|f| f.contains("width under")),
        "130 deg with helper must keep width limit: w={:?} fails={:?}",
        e130_on.width_ratio,
        e130_on.failures
    );
}
